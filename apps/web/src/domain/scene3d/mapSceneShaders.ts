import { CubeTexture, DataTexture, FloatType, RGBAFormat, Vector2, Vector3, type Vector4 } from 'three';
import {
  Break, Continue, Discard, Fn, If, Loop, abs, all, attribute, bitAnd, cameraPosition,
  cameraProjectionMatrix, cameraViewMatrix, clamp, cross, cubeTexture, dFdx, dFdy, dot,
  faceDirection, float, floor, fract, fwidth, greaterThanEqual, int, ivec2, length, lessThan, log2,
  mat3, max, min, mix, mod, modelViewMatrix, modelWorldMatrix, normalize, positionLocal, pow,
  reflect, screenCoordinate, select, shiftRight, sign, smoothstep, sqrt, step, texture, textureLoad,
  transpose, uniform, uniformArray, uv, varying, varyingProperty, vec2, vec3, vec4,
} from 'three/tsl';
import type {
  CubeTextureNode, Node, TextureNode, UniformArrayNode, UniformNode,
} from 'three/webgpu';

import type { MapAlphaMode } from '../../data/mapSceneBinary';
import {
  tslSampleDirectionalActorProbe, type DirectionalActorProbeUniforms,
} from './mapActorProbes';
import { tslMapFogTransfer, type MapFogUniforms } from './mapAtmosphereShader';
import { tslMapAlphaTest, type MipCoverageUniforms } from './mapFoliageCoverage';
import { tslFoliageTransmission, tslFoliageVertexResponse } from './mapFoliageShading';
import { tslFoliageWindOffset } from './mapFoliageWindShader';
import { tslGlassAdditiveTint, tslGlassSunReflection, tslGlassTransmission } from './mapGlassShader';
import {
  tslBakedLocalLightsDetailed, type BakedLocalLightUniforms, type LocalShadowVisibilityFn,
} from './mapLocalLights';
import {
  selectVec4Channel, SURFACE_OCCLUSION_SOURCE, tslDecodeDetailNormal, tslHeightmapPom,
  tslMapParallax, tslSelfIllumination, tslShadeMappedSurface, tslSurfaceCoord,
  type MapParallaxUniforms, type SurfaceResponseBindings,
} from './mapSurfaceResponse';
import {
  tslShadeWater, WATER_SHADER_KIND, type WaterOpaqueSceneUniforms, type WaterShaderUniforms,
} from './mapWaterShader';
import {
  tslNewBorder, tslOldBorder, tslSamplePackedWetWaves, tslWetLayerHeight,
  type BorderRoughnessBindings, type WetnessBindings,
} from './mapWetness';
import { tslSkyBackdropRadiance, type SkyBackdropUniforms } from './skyEffects';
import {
  tslClipPlaneDiscard, tslLinearToSrgb, tslMapTonemap, tslTangentFrame,
} from './tslCommon';

export const MAP_ALPHA_MODE = {
  opaque: 'opaque',
  cutout: 'cutout',
  blend: 'blend',
  additive: 'additive',
  multiply: 'multiply',
  mod2x: 'mod2x',
} as const satisfies Record<MapAlphaMode, MapAlphaMode>;

export const MAP_BLEND_KIND = {
  height: 'height',
  mask: 'mask',
  decal: 'decal',
} as const;
export type MapBlendKind = (typeof MAP_BLEND_KIND)[keyof typeof MAP_BLEND_KIND];

export const MAP_ATTRIBUTE = {
  position: 'position',
  uv: 'uv',
  tint: 'tint',
  mapVertexNormal: 'mapVertexNormal',
  mapLightmapUv: 'mapLightmapUv',
  mapLight: 'mapLight',
  mapPaint: 'mapPaint',
  mapUv2: 'mapUv2',
  mapColor: 'mapColor',
} as const;

export const MAP_IBL_LAYOUT = {
  lookupWidth: 1024,
  lookupColMask: 1023,
  lookupRowShift: 10,
  probeStride: 8,
  maxCellProbes: 16,
  maxSamples: 2,
  brdfEdge: 64,
  brdfMaxIndex: 63,
} as const;

export const IBL_PROBE_OFFSET = {
  captureOrRow0: 0,
  fadeOrRow1: 1,
  row2: 2,
  minsSlice: 3,
  maxsFade0: 4,
  projMinsFade1: 5,
  projMaxsFade2: 6,
  normalization: 7,
} as const;

const MAP_BRDF_SOURCE_KIND = {
  texture: 'texture',
  packed: 'packed',
} as const;

const MAP_SHADER_CONFIG = {
  luma: [0.2125, 0.7154, 0.0721] as const,
  iblOctahedronScale: 0.375,
  iblAtlasMaxMip: 3.0,
  iblRemainingCutoff: 0.01,
  iblActorMaxParallaxRoughness: 0.8,
  iblActorParallaxFadeStart: 0.65,
  iblLightmapRoughnessStart: 0.2,
  iblLightmapRoughnessSlope: 10.0,
  iblMinProbeLum: 1e-4,
  brdfMultiScatterDivisor: 21.0,
  vertexNormalCenter: 127.0,
  vertexNormalMissingByte: 255.0,
  vertexLightScale: 4.0,
  ditherDot: [0.06711056, 0.00583715] as const,
  ditherMultiplier: 52.9829189,
  unbakedProbeRange: [1.0 / 1024.0, 1.0 / 256.0] as const,
  waterParallaxScale: 0.7,
  waterParallaxMaxRatio: 20.0,
  projectedWorldScale: 64.0,
  heightBlendWeightCutoff: 0.05,
  paintRemapScale: 1.1,
  paintRemapBias: 0.05,
  heightSoftnessBias: 0.0125,
  heightSoftnessGain: 0.02,
  newBevelPaintScale: 5.0,
  oldBevelPaintScale: 10.0,
  bevelCurvePowerScale: 10.0,
  bevelWidthAttenuation: 0.01,
  oldBevelMinPower: 0.2,
  srgbThreshold: 0.04045,
  srgbLinearScale: 0.9478672986,
  srgbLinearBias: 0.0521327014,
  srgbLowScale: 0.0773993808,
  srgbExponent: 2.4,
  glassDielectricF0: 0.04,
  glassFresnelExponent: 5.0,
  srgbInvGamma: 1.0 / 2.2,
  defaultSimpleRoughness: 0.5,
  maskSoftnessMinPaintAlpha: 0.1,
  borderTintMode: { multiply: 0, replace: 1, mod2x: 2, hue: 3 },
  minSunVisibility: 0.001,
  foliageWindMinPaint: 0.001,
} as const;

const LUMA = vec3(...MAP_SHADER_CONFIG.luma);
const PLACEHOLDER_CUBE = new CubeTexture();
const PLACEHOLDER_ATLAS = new DataTexture(new Uint8Array([0, 0, 0, 255]), 1, 1);
const PLACEHOLDER_LOOKUP = new DataTexture(new Float32Array(4), 1, 1, RGBAFormat, FloatType);

export interface MapTonemapUniforms {
  readonly mapOutputLinear: UniformNode<'bool', boolean>;
  readonly toneCurve: UniformNode<'vec4', Vector4>;
  readonly toneRange: UniformNode<'vec4', Vector4>;
}

export interface MapSkyUniforms extends SkyBackdropUniforms {
  readonly mapSkyMaxLod: UniformNode<'float', number>;
  readonly mapHasSky: UniformNode<'bool', boolean>;
}

export interface MapLocalIblUniforms extends MapSkyUniforms {
  readonly mapHasLocalIbl: UniformNode<'bool', boolean>;
  readonly mapIblAtlas: TextureNode;
  readonly mapIblLookup: TextureNode;
  readonly mapIblGrid: UniformNode<'vec3', Vector3>;
  readonly mapIblOrigin: UniformNode<'vec3', Vector3>;
  readonly mapIblCell: UniformNode<'float', number>;
  readonly mapIblFirstProbe: UniformNode<'int', number>;
  readonly mapIblColumns: UniformNode<'float', number>;
}

export interface MapLightmapUniforms {
  readonly irradianceMap: TextureNode;
  readonly shadowMap: TextureNode;
  readonly shadowMask: UniformNode<'vec4', Vector4>;
  readonly lightmapScale: UniformNode<'vec2', Vector2>;
  readonly directionalMap: TextureNode | null;
}

export type SunShadowVisibilityHook = (
  worldPosNode: Node<'vec3'>,
  geometricNormalNode: Node<'vec3'>,
) => Node<'float'>;

export type SmokeShadowVisibilityHook = (
  worldPosNode: Node<'vec3'>,
) => Node<'float'>;

export type DynamicPointLightingHook = (
  worldPosNode: Node<'vec3'>,
  normalNode: Node<'vec3'>,
) => Node<'vec3'>;

/** Optional Phase 2 shadow & dynamic point-light hooks injected into CS2 map shaders. */
export interface MapShadowHooks {
  readonly sunShadowVisibility?: SunShadowVisibilityHook;
  readonly smokeShadowVisibility?: SmokeShadowVisibilityHook;
  readonly localShadowVisibility?: LocalShadowVisibilityFn;
  readonly dynamicPointLighting?: DynamicPointLightingHook;
}

export interface MapSharedPassUniforms {
  readonly mapDepthOnly: UniformNode<'bool', boolean>;
  readonly mapMaterialTime: UniformNode<'float', number>;
  readonly mapPomStrength: UniformNode<'float', number>;
  readonly mapClipPlane: UniformNode<'vec4', Vector4>;
  readonly tonemap: MapTonemapUniforms;
  readonly localIbl: MapLocalIblUniforms;
  readonly mapIblBrdfStart: UniformNode<'int', number> | null;
  readonly wetWavesRegion: UniformNode<'vec3', Vector3> | null;
  readonly mapBrdf: TextureNode | null;
  readonly fog: MapFogUniforms;
  readonly lightmap: MapLightmapUniforms | null;
  readonly sunDirection: UniformNode<'vec3', Vector3>;
  readonly sunColor: UniformNode<'vec3', Vector3>;
  readonly receivesSun: boolean;
  readonly localLights: BakedLocalLightUniforms | null;
  readonly foliageWindDirection: UniformNode<'vec3', Vector3>;
  readonly foliageWindStrength: UniformNode<'float', number>;
  readonly foliageProbes: DirectionalActorProbeUniforms | null;
  readonly shadowHooks: MapShadowHooks;
}

export function createNeutralLocalIblUniforms(): MapLocalIblUniforms {
  return {
    skyCube: cubeTexture(PLACEHOLDER_CUBE),
    skyIntensity: uniform(new Vector3(0, 0, 0)),
    skyBackdrop: uniform(new Vector3(0, 0, 1)),
    skyYaw: uniform(new Vector2(1, 0)),
    mapSkyMaxLod: uniform(0),
    mapHasSky: uniform(false),
    mapHasLocalIbl: uniform(false),
    mapIblAtlas: texture(PLACEHOLDER_ATLAS),
    mapIblLookup: texture(PLACEHOLDER_LOOKUP),
    mapIblGrid: uniform(new Vector3(0, 0, 0)),
    mapIblOrigin: uniform(new Vector3(0, 0, 0)),
    mapIblCell: uniform(1),
    mapIblFirstProbe: uniform(0, 'int'),
    mapIblColumns: uniform(1),
  };
}

/** Applies CS2 filmic tonemap unless linear HDR output is active. */
export function tslMapTonemapOutput(hdr: Node<'vec3'>, tonemap: MapTonemapUniforms): Node<'vec3'> {
  return select(
    tonemap.mapOutputLinear,
    hdr,
    tslMapTonemap(hdr, tonemap.toneCurve, tonemap.toneRange),
  );
}

/** Converts Three world coordinates (Y up) to Source coordinates (Z up). */
export function tslMapToSource(world: Node<'vec3'>): Node<'vec3'> {
  return vec3(world.x, world.z.negate(), world.y);
}

/** Rotates a Three world direction into the authored Source sky cubemap frame. */
export function tslMapSkyDirection(direction: Node<'vec3'>, skyYaw: Node<'vec2'>): Node<'vec3'> {
  const v = tslMapToSource(direction);
  return vec3(
    skyYaw.x.mul(v.x).add(skyYaw.y.mul(v.y)),
    skyYaw.y.negate().mul(v.x).add(skyYaw.x.mul(v.y)),
    v.z,
  );
}

/** Samples the map sky cubemap at the given mip level. */
export function tslSampleMapSky(
  direction: Node<'vec3'>,
  lod: Node<'float'>,
  sky: MapSkyUniforms,
): Node<'vec3'> {
  const sampled = sky.skyCube
    .sample(tslMapSkyDirection(direction, sky.skyYaw))
    .level(clamp(lod, 0.0, sky.mapSkyMaxLod))
    .rgb.mul(sky.skyIntensity);
  return select(sky.mapHasSky, sampled, vec3(0.0));
}

/** Reads an entry from the 1024-wide float lookup table `mapIblLookup`. */
export function tslMapIblEntry(lookup: TextureNode, index: Node<'int'>): Node<'vec4'> {
  const col = bitAnd(index, int(MAP_IBL_LAYOUT.lookupColMask));
  const row = shiftRight(index, int(MAP_IBL_LAYOUT.lookupRowShift));
  return textureLoad(lookup, ivec2(col, row), int(0));
}

function tslMapOctahedron(direction: Node<'vec3'>): Node<'vec2'> {
  const p = direction.div(max(dot(abs(direction), vec3(1.0)), float(1e-5)));
  const signs = vec2(
    select(p.x.greaterThanEqual(0.0), float(1.0), float(-1.0)),
    select(p.y.greaterThanEqual(0.0), float(1.0), float(-1.0)),
  );
  const folded = vec2(1.0).sub(abs(vec2(p.y, p.x))).mul(signs);
  const oct = select(p.z.lessThan(0.0), folded, p.xy);
  return oct.mul(MAP_SHADER_CONFIG.iblOctahedronScale).add(0.5);
}

/** Evaluates CS2 local cubemap reflection grid + box parallax + sky fallback in pure TSL. */
export function tslSampleLocalReflectionDetailed(
  worldPos: Node<'vec3'>,
  worldReflectDir: Node<'vec3'>,
  roughnessIn: Node<'float'>,
  ibl: MapLocalIblUniforms,
  options: { readonly isMapSurface?: boolean; readonly wetness?: boolean } = {},
): { readonly color: Node<'vec3'>; readonly normalization: Node<'vec4'> } {
  const isMapSurface = options.isMapSurface ?? true;
  const isWet = options.wetness ?? false;
  const roughness = clamp(roughnessIn, 0.0, 1.0);
  const result = vec3(0.0).toVar();
  const normalization = vec4(0.0).toVar();
  const remaining = float(1.0).toVar();

  const readEntry = (idx: Node<'int'>) => tslMapIblEntry(ibl.mapIblLookup, idx);

  const sampleTile = (slice: Node<'float'>, dir: Node<'vec3'>): Node<'vec3'> => {
    const tile = vec2(mod(slice, ibl.mapIblColumns), floor(slice.div(ibl.mapIblColumns)));
    const r = isMapSurface ? sqrt(roughness) : roughness;
    return ibl.mapIblAtlas
      .sample(tile.add(tslMapOctahedron(dir)).div(ibl.mapIblColumns))
      .level(r.mul(MAP_SHADER_CONFIG.iblAtlasMaxMip)).rgb;
  };

  If(ibl.mapHasLocalIbl, () => {
    const p = tslMapToSource(worldPos);
    const dir = tslMapToSource(worldReflectDir);
    const cell = floor(p.sub(ibl.mapIblOrigin).div(ibl.mapIblCell));
    If(all(greaterThanEqual(cell, vec3(0.0))).and(all(lessThan(cell, ibl.mapIblGrid))), () => {
      const cellIndex = cell.x.add(ibl.mapIblGrid.x.mul(cell.y.add(ibl.mapIblGrid.y.mul(cell.z)))).toInt();
      const header = readEntry(cellIndex);
      const overflow = vec4(0.0).toVar();
      const samples = int(0).toVar();
      const probeCount = header.x.toInt();

      Loop({ start: int(0), end: int(MAP_IBL_LAYOUT.maxCellProbes), type: 'int', condition: '<' }, ({ i }) => {
        If(i.greaterThanEqual(probeCount), () => {
          Break();
        });
        const probe = int(0).toVar();
        If(i.lessThan(int(2)), () => {
          probe.assign(select(i.equal(int(0)), header.z, header.w).toInt());
        }).Else(() => {
          const offset = i.sub(int(2));
          const lane = bitAnd(offset, int(3));
          If(lane.equal(int(0)), () => {
            overflow.assign(readEntry(header.y.toInt().add(shiftRight(offset, int(2)))));
          });
          const laneVal = select(
            lane.lessThan(int(2)),
            select(lane.equal(int(0)), overflow.x, overflow.y),
            select(lane.equal(int(2)), overflow.z, overflow.w),
          );
          probe.assign(laneVal.toInt());
        });

        const at = ibl.mapIblFirstProbe.add(probe.mul(int(MAP_IBL_LAYOUT.probeStride)));
        const low = readEntry(at.add(int(IBL_PROBE_OFFSET.minsSlice)));
        const high = readEntry(at.add(int(IBL_PROBE_OFFSET.maxsFade0)));
        const axisAligned = low.w.lessThan(0.0);
        const q = p.toVar();
        const rowX = vec3(1.0, 0.0, 0.0).toVar();
        const rowY = vec3(0.0, 1.0, 0.0).toVar();
        const rowZ = vec3(0.0, 0.0, 1.0).toVar();

        If(axisAligned.not(), () => {
          const rx = readEntry(at.add(int(IBL_PROBE_OFFSET.captureOrRow0)));
          const ry = readEntry(at.add(int(IBL_PROBE_OFFSET.fadeOrRow1)));
          const rz = readEntry(at.add(int(IBL_PROBE_OFFSET.row2)));
          rowX.assign(rx.xyz);
          rowY.assign(ry.xyz);
          rowZ.assign(rz.xyz);
          q.assign(vec3(dot(rx.xyz, p).add(rx.w), dot(ry.xyz, p).add(ry.w), dot(rz.xyz, p).add(rz.w)));
        });

        const inside = min(q.sub(low.xyz), high.xyz.sub(q));
        If(min(inside.x, min(inside.y, inside.z)).lessThan(0.0), () => {
          Continue();
        });

        const capture = select(axisAligned, readEntry(at.add(int(IBL_PROBE_OFFSET.captureOrRow0))), vec4(0.0));
        const separateProjection = capture.w.equal(0.0);
        const boxMin = select(separateProjection, readEntry(at.add(int(IBL_PROBE_OFFSET.projMinsFade1))), low);
        const boxMax = select(separateProjection, readEntry(at.add(int(IBL_PROBE_OFFSET.projMaxsFade2))), high);
        const invFade = select(axisAligned, readEntry(at.add(int(IBL_PROBE_OFFSET.fadeOrRow1))).xyz, vec3(high.w, boxMin.w, boxMax.w));
        const edge = clamp(inside.mul(invFade), 0.0, 1.0);
        const weight = min(edge.x, min(edge.y, edge.z)).toVar();
        If(weight.lessThanEqual(0.0), () => {
          Continue();
        });
        if (isWet) {
          weight.mulAssign(weight.mul(float(3.0).sub(weight.mul(2.0))));
        }

        const corrected = dir.toVar();
        const maxParallaxRoughness = isMapSurface ? 1.0 : MAP_SHADER_CONFIG.iblActorMaxParallaxRoughness;
        If(roughness.lessThan(maxParallaxRoughness), () => {
          const ray = select(
            axisAligned,
            dir,
            vec3(dot(rowX, dir), dot(rowY, dir), dot(rowZ, dir)),
          );
          const raySign = vec3(
            select(ray.x.greaterThanEqual(0.0), float(1.0), float(-1.0)),
            select(ray.y.greaterThanEqual(0.0), float(1.0), float(-1.0)),
            select(ray.z.greaterThanEqual(0.0), float(1.0), float(-1.0)),
          );
          const inv = raySign.div(max(abs(ray), vec3(1e-5)));
          const a = boxMin.xyz.sub(q).mul(inv);
          const b = boxMax.xyz.sub(q).mul(inv);
          const enter = min(a, b);
          const exit = max(a, b);
          const dist = min(exit.x, min(exit.y, exit.z));
          If(dist.greaterThanEqual(max(float(0.0), max(enter.x, max(enter.y, enter.z)))), () => {
            const hit = q.add(ray.mul(dist)).sub(capture.xyz);
            If(dot(hit, hit).greaterThan(1e-5), () => {
              const worldHit = select(
                axisAligned,
                hit,
                rowX.mul(hit.x).add(rowY.mul(hit.y)).add(rowZ.mul(hit.z)),
              );
              const normHit = normalize(worldHit);
              if (isMapSurface) {
                corrected.assign(mix(normHit, dir, roughness));
              } else {
                corrected.assign(select(
                  roughness.greaterThan(MAP_SHADER_CONFIG.iblActorParallaxFadeStart),
                  mix(normHit, dir, smoothstep(MAP_SHADER_CONFIG.iblActorParallaxFadeStart, MAP_SHADER_CONFIG.iblActorMaxParallaxRoughness, roughness)),
                  normHit,
                ));
              }
            });
          });
        });

        const slice = select(axisAligned, low.w.negate().sub(1.0), low.w);
        result.addAssign(sampleTile(slice, corrected).mul(remaining.mul(weight)));
        normalization.addAssign(readEntry(at.add(int(IBL_PROBE_OFFSET.normalization))).mul(remaining.mul(weight)));
        remaining.mulAssign(float(1.0).sub(weight));

        if (isWet) {
          If(remaining.lessThan(MAP_SHADER_CONFIG.iblRemainingCutoff), () => {
            Break();
          });
        } else {
          samples.addAssign(int(1));
          If(samples.equal(int(MAP_IBL_LAYOUT.maxSamples)).or(remaining.lessThan(MAP_SHADER_CONFIG.iblRemainingCutoff)), () => {
            Break();
          });
        }
      });
    });
  });

  if (isWet) {
    const coverage = float(1.0).sub(remaining);
    If(coverage.greaterThan(0.0), () => {
      normalization.divAssign(coverage);
      result.divAssign(coverage);
      remaining.assign(0.0);
    });
  }

  If(remaining.greaterThan(0.0), () => {
    result.addAssign(tslSampleMapSky(worldReflectDir, roughness.mul(ibl.mapSkyMaxLod), ibl).mul(remaining));
  });

  return { color: result, normalization };
}

export function tslSampleLocalReflection(
  worldPos: Node<'vec3'>,
  worldReflectDir: Node<'vec3'>,
  roughness: Node<'float'>,
  ibl: MapLocalIblUniforms,
  options?: { readonly isMapSurface?: boolean; readonly wetness?: boolean },
): Node<'vec3'> {
  return tslSampleLocalReflectionDetailed(worldPos, worldReflectDir, roughness, ibl, options).color;
}

export function tslSampleSurfaceReflection(
  position: Node<'vec3'>,
  ray: Node<'vec3'>,
  normal: Node<'vec3'>,
  roughness: Node<'float'>,
  metalness: Node<'float'>,
  irradiance: Node<'vec3'>,
  ibl: MapLocalIblUniforms,
  options: { readonly hasLightmap: boolean; readonly wetness: boolean },
): Node<'vec3'> {
  if (!options.hasLightmap) {
    return tslSampleLocalReflection(position, ray, roughness, ibl, { isMapSurface: true, wetness: options.wetness });
  }
  const result = irradiance.toVar();
  const lightmapAmount = options.wetness
    ? float(0.0)
    : select(
      ibl.mapHasLocalIbl,
      clamp(roughness.sub(MAP_SHADER_CONFIG.iblLightmapRoughnessStart).mul(MAP_SHADER_CONFIG.iblLightmapRoughnessSlope), 0.0, 1.0)
        .mul(float(1.0).sub(metalness)),
      float(0.0),
    );
  If(lightmapAmount.lessThan(1.0), () => {
    const sampled = tslSampleLocalReflectionDetailed(position, ray, roughness, ibl, {
      isMapSurface: true,
      wetness: options.wetness,
    });
    result.assign(sampled.color);
    If(ibl.mapHasLocalIbl, () => {
      const probeLum = float(0.0).toVar();
      If(sampled.normalization.w.greaterThan(0.0), () => {
        probeLum.assign(dot(vec4(tslMapToSource(normal), 1.0), sampled.normalization));
      }).Else(() => {
        probeLum.assign(dot(
          tslSampleLocalReflection(position, normal, float(1.0), ibl, { isMapSurface: true, wetness: options.wetness }),
          LUMA,
        ));
      });
      const cap = options.wetness ? float(1.0).add(roughness) : float(1.0);
      const visibility = select(
        probeLum.greaterThan(MAP_SHADER_CONFIG.iblMinProbeLum),
        min(cap, dot(irradiance, LUMA).div(max(probeLum, float(MAP_SHADER_CONFIG.iblMinProbeLum)))),
        float(1.0),
      );
      result.assign(mix(result.mul(visibility), irradiance, lightmapAmount));
    });
  });
  return result;
}

export function tslMapEnvironmentFresnel(
  f0: Node<'vec3'>,
  noV: Node<'float'>,
  roughness: Node<'float'>,
): Node<'vec3'> {
  const grazing = float(1.0).sub(clamp(noV, 0.0, 1.0));
  const sq = grazing.mul(grazing);
  return f0.add(max(vec3(float(1.0).sub(roughness)), f0).sub(f0).mul(sq.mul(sq).mul(grazing)));
}

export function tslMapSpecularDirection(
  n: Node<'vec3'>,
  view: Node<'vec3'>,
  roughness: Node<'float'>,
): Node<'vec3'> {
  const alpha = roughness.mul(roughness);
  const smoothness = float(1.0).sub(alpha);
  return normalize(mix(n, reflect(view.negate(), n), smoothness.mul(sqrt(smoothness).add(alpha))));
}

/** Evaluates CS2 split-sum environment BRDF (single + multi-scattering) from LUT or packed lookup table. */
export function tslMapEnvironmentBrdf(
  f0: Node<'vec3'>,
  noV: Node<'float'>,
  roughness: Node<'float'>,
  source:
    | { readonly kind: typeof MAP_BRDF_SOURCE_KIND.texture; readonly mapBrdf: TextureNode }
    | { readonly kind: typeof MAP_BRDF_SOURCE_KIND.packed; readonly lookup: TextureNode; readonly start: Node<'int'> },
): { readonly single: Node<'vec3'>; readonly multi: Node<'vec3'> } {
  const { brdfEdge, brdfMaxIndex } = MAP_IBL_LAYOUT;
  const coord = vec2(roughness, sqrt(float(1.0).sub(clamp(noV, 0.0, 1.0))));
  let brdf: Node<'vec2'>;
  if (source.kind === MAP_BRDF_SOURCE_KIND.packed) {
    const p = coord.mul(brdfMaxIndex);
    const a = ivec2(p.x.toInt(), p.y.toInt());
    const b = (min as unknown as (x: Node<'ivec2'>, y: Node<'ivec2'>) => Node<'ivec2'>)(
      a.add(ivec2(1, 1)),
      ivec2(brdfMaxIndex, brdfMaxIndex),
    );
    const f = fract(p);
    const readBrdf = (pt: Node<'ivec2'>) =>
      tslMapIblEntry(source.lookup, source.start.add(pt.y.mul(int(brdfEdge))).add(pt.x)).rg;
    const row0 = mix(readBrdf(a), readBrdf(ivec2(b.x, a.y)), f.x);
    const row1 = mix(readBrdf(ivec2(a.x, b.y)), readBrdf(b), f.x);
    brdf = mix(row0, row1, f.y);
  } else {
    brdf = source.mapBrdf.sample(coord.mul(brdfMaxIndex / brdfEdge).add(0.5 / brdfEdge)).level(float(0)).rg;
  }
  const single = mix(vec3(brdf.x), vec3(brdf.y), f0);
  const missing = float(1.0).sub(brdf.y);
  const average = f0.add(vec3(1.0).sub(f0).div(MAP_SHADER_CONFIG.brdfMultiScatterDivisor));
  const multi = single.mul(average).mul(missing).div(max(vec3(1.0).sub(average.mul(missing)), vec3(1e-5)));
  return { single, multi };
}

/* ── Height & Mask Blend Config ─────────────────────────────────────────── */

export interface HeightBlendBindings {
  readonly kind: typeof MAP_BLEND_KIND.height;
  readonly layerCount: number;
  readonly newBlending: boolean;
  readonly layerColors: readonly (TextureNode | null)[]; // index 0 uses primary map
  readonly layerHeights: readonly (TextureNode | null)[];
  readonly heightArray: TextureNode | null;
  readonly heightSlices: readonly number[]; // -1 when using 2D sampler
  readonly overlayMap: TextureNode | null;
  readonly overlayLayerStrength: UniformNode<'vec3', Vector3> | null;
  readonly overlayMaskStrength: UniformNode<'vec3', Vector3> | null;
  readonly overlayContrast: UniformNode<'vec2', Vector2> | null;
  readonly layerRowU: readonly [UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>];
  readonly layerRowV: readonly [UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>];
  readonly layerSet: readonly [number, number, number, number];
  readonly heightBand: readonly [UniformNode<'vec4', Vector4>, UniformNode<'vec4', Vector4>, UniformNode<'vec4', Vector4>];
  readonly heightResolution: readonly [UniformNode<'vec2', Vector2>, UniformNode<'vec2', Vector2>, UniformNode<'vec2', Vector2>];
  readonly blendDistanceSoftness: UniformNode<'float', number>;
  readonly layerMix: readonly [UniformNode<'vec4', Vector4>, UniformNode<'vec4', Vector4>, UniformNode<'vec4', Vector4>];
  readonly layerMask: readonly [UniformNode<'vec4', Vector4>, UniformNode<'vec4', Vector4>, UniformNode<'vec4', Vector4>];
  readonly correctRows: readonly UniformNode<'vec4', Vector4>[]; // 9 entries
  readonly tintedRows: readonly UniformNode<'vec4', Vector4>[];  // 9 entries
  readonly facing: readonly [UniformNode<'vec4', Vector4>, UniformNode<'vec4', Vector4>];
  readonly facingRange: readonly [UniformNode<'vec2', Vector2>, UniformNode<'vec2', Vector2>];
  readonly modelTintAmount: UniformNode<'float', number>;
  readonly colorTint: UniformNode<'vec3', Vector3>;
  readonly borderColor: readonly [UniformNode<'vec4', Vector4>, UniformNode<'vec4', Vector4>] | null;
  readonly borderRoughnessEnabled: UniformNode<'vec2', Vector2> | null;
}

export interface MaskBlendBindings {
  readonly kind: typeof MAP_BLEND_KIND.mask;
  readonly layerColor2: TextureNode;
  readonly tint1: UniformNode<'vec3', Vector3>;
  readonly tint2: UniformNode<'vec3', Vector3>;
  readonly layerRowU: readonly [UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>];
  readonly layerRowV: readonly [UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>];
  readonly mask: {
    readonly blendMask: TextureNode;
    readonly maskChannel: UniformNode<'vec4', Vector4>;
    readonly maskSoftness: UniformNode<'vec3', Vector3>;
    readonly border: UniformNode<'vec3', Vector3>;
    readonly borderTint: UniformNode<'vec3', Vector3>;
  } | null;
}

export interface DecalBlendBindings {
  readonly kind: typeof MAP_BLEND_KIND.decal;
  readonly decalMap: TextureNode;
  readonly decalMultiply: UniformNode<'float', number>;
}

export interface TwoTextureBindings {
  readonly layerRowU: readonly [UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>];
  readonly layerRowV: readonly [UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>];
  readonly mapSecondTexture: TextureNode;
  readonly mapPrimaryUvRate: UniformNode<'vec2', Vector2>;
}

export interface GlassBindings {
  readonly mapGlassTint: TextureNode;
  readonly mapGlassOpacity: UniformNode<'vec2', Vector2>;
  readonly mapGlassRoughness: UniformNode<'float', number>;
}

export interface MapSurfaceShaderConfig {
  readonly shared: MapSharedPassUniforms;
  readonly mapTex: TextureNode;
  readonly alpha: MapAlphaMode;
  readonly alphaTest: UniformNode<'float', number>;
  readonly opacity: UniformNode<'float', number>;
  readonly alphaToCoverage: boolean;
  readonly mipCoverage: MipCoverageUniforms | null;
  readonly alphaEdgeStrength: UniformNode<'float', number> | null;
  readonly uvTransform: UniformNode<'vec4', Vector4>;
  readonly uv2Transform: UniformNode<'vec4', Vector4>;
  readonly depthLift: UniformNode<'float', number>;
  readonly mapReflectance: UniformNode<'float', number>;
  readonly placementOpacity: UniformNode<'float', number> | null;
  readonly clippingEnabled: boolean;
  readonly hasVertexNormal: boolean;
  readonly keepBackfaceNormal: boolean;
  readonly hasLightmap: boolean;
  readonly hasVertexLight: boolean;
  readonly receivesLocalLights: boolean;
  readonly hasPixelProbes: boolean;
  readonly hasFog: boolean;
  readonly fogOwnCube: boolean;
  readonly hasLocalReflection: boolean;
  readonly useEnvironmentBrdf: boolean;
  readonly packEnvironmentBrdf: boolean;
  readonly packWetWaves: boolean;
  readonly hasDirectionalLightmap: boolean;
  readonly specularAA: boolean;
  readonly skyCopy: boolean;
  readonly hasPaint: boolean;
  readonly hasSecondUv: boolean;
  readonly gridOrigin: UniformNode<'vec3', Vector3> | null;
  readonly gridStep: UniformNode<'vec3', Vector3> | null;
  readonly tintMask: TextureNode | null;
  readonly metalness: { readonly fromTextureAlpha: boolean; readonly value: UniformNode<'float', number> } | null;
  readonly blend: HeightBlendBindings | MaskBlendBindings | DecalBlendBindings | null;
  readonly twoTexture: TwoTextureBindings | null;
  readonly surface: SurfaceResponseBindings;
  readonly surfaceMotion: UniformNode<'vec4', Vector4> | null;
  readonly wetness: WetnessBindings | null;
  readonly borderRoughness: BorderRoughnessBindings | null;
  readonly glass: GlassBindings | null;
  readonly parallax: MapParallaxUniforms | null;
  readonly water: WaterShaderUniforms | null;
  readonly waterOpaqueScene: WaterOpaqueSceneUniforms | null;
  readonly waterOptics: UniformNode<'vec2', Vector2> | null;
}

/** Builds the vertex and fragment TSL nodes for any CS2 map surface material. */
export function tslBuildMapSurfaceMaterialNodes(config: MapSurfaceShaderConfig): {
  readonly vertexNode: Node<'vec4'>;
  readonly fragmentNode: Node<'vec4'>;
} {
  const { shared } = config;
  const isModulate = config.alpha === MAP_ALPHA_MODE.multiply || config.alpha === MAP_ALPHA_MODE.mod2x;
  const modulateNeutral = config.alpha === MAP_ALPHA_MODE.mod2x ? 0.5 : 1.0;
  const isBlended = config.alpha !== MAP_ALPHA_MODE.opaque && config.alpha !== MAP_ALPHA_MODE.cutout;
  const isAdditiveFog = config.alpha === MAP_ALPHA_MODE.additive && config.hasFog;
  const isHeight = config.blend?.kind === MAP_BLEND_KIND.height;
  const isMask = config.blend?.kind === MAP_BLEND_KIND.mask;
  const isDecal = config.blend?.kind === MAP_BLEND_KIND.decal;
  const hasLayerUvs = isHeight || isMask || config.twoTexture !== null;
  const needsSourcePos = isHeight || config.surface.needsProjected || config.wetness !== null;

  // Varyings passed from vertexNode to fragmentNode
  const vMapUv = varyingProperty('vec2', 'vMapUv');
  const vTint = varyingProperty('vec4', 'vMapTint');
  const vWorldPos = varyingProperty('vec3', 'vMapWorldPos');
  const vClipZW = varyingProperty('vec2', 'vMapClipZW');
  const vMapVertexNormal = config.hasVertexNormal ? varyingProperty('vec3', 'vMapVertexNormal') : null;
  const vMapLight = config.hasVertexLight ? varyingProperty('vec4', 'vMapLight') : null;
  const vPaint = config.hasPaint ? varyingProperty('vec4', 'vMapPaint') : null;
  const vSurfaceUv = config.surface.surfaceLayerCount > 0 || config.wetness !== null
    ? varyingProperty('vec4', 'vMapSurfaceUv') : null;
  const vLayerUv01 = hasLayerUvs ? varyingProperty('vec4', 'vMapLayerUv01') : null;
  const vLayerUv23 = (isHeight || isMask) ? varyingProperty('vec4', 'vMapLayerUv23') : null;
  const vVertexPaint = isHeight ? varyingProperty('vec3', 'vMapVertexPaint') : null;
  const vSourcePosition = needsSourcePos ? varyingProperty('vec3', 'vMapSourcePos') : null;
  const vDecalUv = isDecal ? varyingProperty('vec2', 'vMapDecalUv') : null;
  const vSelfIllumUv = config.surface.selfIllum?.useSecondaryUv ? varyingProperty('vec2', 'vMapSelfIllumUv') : null;
  const vFoliageHeightAlpha = config.surface.foliageShading.vertexLighting !== null
    ? varyingProperty('vec2', 'vMapFoliageHeightAlpha') : null;

  // Centroid varying for lightmap UVs so triangle edges never sample neighbouring charts.
  const vLightmapUv = config.hasLightmap && shared.lightmap !== null
    ? varying(attribute(MAP_ATTRIBUTE.mapLightmapUv, 'vec2').mul(shared.lightmap.lightmapScale), 'vMapLightmapUv')
      .setInterpolation('perspective', 'centroid')
    : null;

  const vertexNode = Fn(() => {
    const rawUv = uv();
    const mapUv = rawUv.mul(config.uvTransform.xy).add(config.uvTransform.zw);
    vMapUv.assign(mapUv);

    const rawTint = attribute(MAP_ATTRIBUTE.tint, 'vec4');
    const tintHigh = pow(
      max(rawTint.rgb.mul(MAP_SHADER_CONFIG.srgbLinearScale).add(MAP_SHADER_CONFIG.srgbLinearBias), vec3(0.0)),
      vec3(MAP_SHADER_CONFIG.srgbExponent),
    );
    const tintLow = rawTint.rgb.mul(MAP_SHADER_CONFIG.srgbLowScale);
    vTint.assign(vec4(mix(tintHigh, tintLow, rawTint.rgb.lessThanEqual(MAP_SHADER_CONFIG.srgbThreshold).toVec3()), rawTint.a));

    if (vMapLight !== null) {
      const ml = attribute(MAP_ATTRIBUTE.mapLight, 'vec4');
      vMapLight.assign(vec4(ml.rgb.mul(ml.rgb).mul(MAP_SHADER_CONFIG.vertexLightScale), ml.a));
    }
    if (vPaint !== null) {
      vPaint.assign(attribute(MAP_ATTRIBUTE.mapPaint, 'vec4'));
    }

    const secondUv = config.hasSecondUv
      ? attribute(MAP_ATTRIBUTE.mapUv2, 'vec2').mul(config.uv2Transform.xy).add(config.uv2Transform.zw)
      : vec2(0.0);

    if (vSelfIllumUv !== null) {
      vSelfIllumUv.assign(secondUv);
    }
    if (vDecalUv !== null) {
      vDecalUv.assign(secondUv);
    }
    if (vSurfaceUv !== null) {
      const primarySurfaceUv = hasLayerUvs || config.surface.surfaceUvGrid === null
        ? mapUv
        : rawUv.mul(config.surface.surfaceUvGrid.xy).add(config.surface.surfaceUvGrid.zw);
      vSurfaceUv.assign(vec4(primarySurfaceUv, secondUv));
    }

    if (config.blend?.kind === MAP_BLEND_KIND.height && vLayerUv01 !== null && vLayerUv23 !== null) {
      const hb = config.blend;
      const computeLayerUv = (idx: 0 | 1 | 2 | 3) => {
        const src = vec3(config.hasSecondUv && hb.layerSet[idx] > 1.5 ? secondUv : mapUv, 1.0);
        return vec2(dot(hb.layerRowU[idx], src), dot(hb.layerRowV[idx], src));
      };
      vLayerUv01.assign(vec4(computeLayerUv(0), computeLayerUv(1)));
      vLayerUv23.assign(vec4(computeLayerUv(2), computeLayerUv(3)));
    } else if (config.blend?.kind === MAP_BLEND_KIND.mask && vLayerUv01 !== null && vLayerUv23 !== null) {
      const mb = config.blend;
      const src = vec3(mapUv, 1.0);
      const u0 = vec2(dot(mb.layerRowU[0], src), dot(mb.layerRowV[0], src));
      const u1 = vec2(dot(mb.layerRowU[1], src), dot(mb.layerRowV[1], src));
      const u2 = vec2(dot(mb.layerRowU[2], src), dot(mb.layerRowV[2], src));
      vLayerUv01.assign(vec4(u0, u1));
      vLayerUv23.assign(vec4(u2, vec2(0.0)));
    } else if (config.twoTexture !== null && vLayerUv01 !== null) {
      const tt = config.twoTexture;
      const src = vec3(mapUv, 1.0);
      const u0 = vec2(dot(tt.layerRowU[0], src), dot(tt.layerRowV[0], src))
        .add(fract(tt.mapPrimaryUvRate.mul(shared.mapMaterialTime)));
      const u1 = vec2(dot(tt.layerRowU[1], src), dot(tt.layerRowV[1], src));
      vLayerUv01.assign(vec4(u0, u1));
    }

    const needsMapColor = isHeight || config.surface.foliageWind !== null || vFoliageHeightAlpha !== null;
    const mapColorAttr = needsMapColor ? attribute(MAP_ATTRIBUTE.mapColor, 'vec4') : null;
    if (config.blend?.kind === MAP_BLEND_KIND.height && vVertexPaint !== null && mapColorAttr !== null) {
      vVertexPaint.assign(config.blend.colorTint.mul(mix(vec3(1.0), mapColorAttr.rgb, mapColorAttr.a)));
    }
    if (vFoliageHeightAlpha !== null && mapColorAttr !== null) {
      vFoliageHeightAlpha.assign(vec2(mapColorAttr.x, mapColorAttr.w));
    }
    if (vSourcePosition !== null && config.gridStep !== null && config.gridOrigin !== null) {
      vSourcePosition.assign(positionLocal.mul(config.gridStep).add(config.gridOrigin));
    }

    if (vMapVertexNormal !== null) {
      const packed = attribute(MAP_ATTRIBUTE.mapVertexNormal, 'vec2');
      const octRaw = packed.sub(MAP_SHADER_CONFIG.vertexNormalCenter).div(MAP_SHADER_CONFIG.vertexNormalCenter);
      const normalZ = float(1.0).sub(abs(octRaw.x)).sub(abs(octRaw.y));
      const oct = octRaw.sub(sign(octRaw).mul(max(normalZ.negate(), float(0.0))));
      const matCol = (i: number): Node<'vec4'> =>
        (modelWorldMatrix as unknown as { element(index: number): Node<'vec4'> }).element(i);
      const c0 = normalize(matCol(0).xyz);
      const c1 = normalize(matCol(1).xyz);
      const c2 = normalize(matCol(2).xyz);
      const decoded = normalize(vec3(oct, normalZ));
      const rotated = c0.mul(decoded.x).add(c1.mul(decoded.y)).add(c2.mul(decoded.z));
      vMapVertexNormal.assign(select(packed.x.equal(MAP_SHADER_CONFIG.vertexNormalMissingByte), vec3(0.0), rotated));
    }

    const worldPos = modelWorldMatrix.mul(vec4(positionLocal, 1.0)).xyz.toVar();

    if (config.water !== null && config.water.kind === WATER_SHADER_KIND.fancy && config.waterOpaqueScene !== null && config.waterOptics !== null) {
      const waterView = cameraPosition.sub(worldPos).toVar();
      waterView.y.addAssign(config.waterOptics.x);
      const rawParallax = waterView.xz
        .mul(float(MAP_SHADER_CONFIG.waterParallaxScale).div(max(abs(waterView.y), float(1e-4))))
        .mul(sign(waterView.y));
      const parallax = rawParallax.mul(
        config.waterOptics.x.mul(min(float(1.0), float(MAP_SHADER_CONFIG.waterParallaxMaxRatio).div(max(length(rawParallax), float(1e-4))))),
      );
      worldPos.x.addAssign(parallax.x);
      worldPos.z.addAssign(parallax.y);
    }

    if (config.surface.foliageWind !== null && mapColorAttr !== null) {
      const srcPos = tslMapToSource(worldPos);
      const windOffset = tslFoliageWindOffset(
        srcPos,
        clamp(mapColorAttr, vec4(MAP_SHADER_CONFIG.foliageWindMinPaint), vec4(1.0)),
        config.surface.foliageWind,
      );
      worldPos.addAssign(vec3(windOffset.x, windOffset.z, windOffset.y.negate()));
    }

    vWorldPos.assign(worldPos);
    const mvPos = cameraViewMatrix.mul(vec4(worldPos, 1.0)).xyz;
    const lifted = mvPos.mul(float(1.0).sub(config.depthLift.div(max(length(mvPos), float(1e-5)))));
    const clip = cameraProjectionMatrix.mul(vec4(lifted, 1.0));
    vClipZW.assign(vec2(clip.z, clip.w));
    return clip;
  })();

  const fragmentNode = Fn(() => {
    // 1. Cutaway roof clipping plane discard (world space)
    if (config.clippingEnabled) {
      tslClipPlaneDiscard(vWorldPos, shared.mapClipPlane);
    }

    // 2. Placement distance-fade dither discard
    const placementOpacity = config.placementOpacity;
    if (placementOpacity !== null) {
      If(placementOpacity.lessThan(1.0), () => {
        const threshold = fract(
          fract(dot(floor(screenCoordinate.xy), vec2(...MAP_SHADER_CONFIG.ditherDot))).mul(MAP_SHADER_CONFIG.ditherMultiplier),
        );
        If(placementOpacity.lessThanEqual(threshold), () => {
          Discard();
        });
      });
    }

    // Geometric & shading normal helpers in world space
    const viewVec = cameraPosition.sub(vWorldPos);
    const viewDir = normalize(viewVec);
    const faceNormal = normalize(cross(dFdx(vWorldPos), dFdy(vWorldPos)));
    const orientedFaceNormal = config.keepBackfaceNormal
      ? faceNormal.mul(faceDirection)
      : faceNormal;
    const baseNormal = (() => {
      if (vMapVertexNormal !== null) {
        const hasVertN = dot(vMapVertexNormal, vMapVertexNormal).greaterThan(1e-6);
        const normVert = normalize(vMapVertexNormal);
        const orientedVert = config.keepBackfaceNormal
          ? normVert
          : normVert.mul(faceDirection);
        return select(hasVertN, orientedVert, orientedFaceNormal);
      }
      return orientedFaceNormal;
    })();

    const mapTint = (coord: Node<'vec2'>): Node<'vec3'> =>
      config.tintMask !== null
        ? mix(vec3(1.0), vTint.rgb, config.tintMask.sample(coord).r)
        : vTint.rgb;

    const mapLighting = (directional: Node<'float'>): Node<'vec4'> => {
      if (config.hasLightmap && shared.lightmap !== null && vLightmapUv !== null) {
        const bakedRgb = shared.lightmap.irradianceMap.sample(vLightmapUv).rgb;
        const bakedSun = float(1.0).sub(dot(shared.lightmap.shadowMap.sample(vLightmapUv), shared.lightmap.shadowMask));
        if (vMapLight !== null) {
          const probes = max(max(vMapLight.r, vMapLight.g), vMapLight.b);
          const bakedMax = max(max(bakedRgb.r, bakedRgb.g), bakedRgb.b);
          const unbaked = select(
            probes.greaterThan(0.0),
            float(1.0).sub(smoothstep(
              MAP_SHADER_CONFIG.unbakedProbeRange[0],
              MAP_SHADER_CONFIG.unbakedProbeRange[1],
              bakedMax.div(max(probes, float(1e-6))),
            )),
            float(0.0),
          );
          return vec4(mix(bakedRgb.mul(directional), vMapLight.rgb, unbaked), bakedSun);
        }
        return vec4(bakedRgb.mul(directional), bakedSun);
      }
      if (vMapLight !== null) return vMapLight;
      return vec4(1.0, 1.0, 1.0, 0.0);
    };

    const pixelProbeLight = config.hasPixelProbes && shared.foliageProbes !== null
      ? (baked: Node<'vec4'>, n: Node<'vec3'>): Node<'vec4'> => {
        const sampled = select(
          shared.foliageProbes!.actorProbeBoxCount.greaterThan(int(0)),
          tslSampleDirectionalActorProbe(vWorldPos, n, shared.foliageProbes!),
          baked,
        );
        return config.surface.foliageShading.isFoliage
          ? sampled
          : select(faceDirection.greaterThan(0.0), baked, sampled);
      }
      : null;

    const mapSurfaceLighting = (n: Node<'vec3'>): Node<'vec4'> => {
      const baked = mapLighting(float(1.0));
      return pixelProbeLight !== null ? pixelProbeLight(baked, n) : baked;
    };

    const mapSunVisibility = (baked: Node<'float'>, noL: Node<'float'>, geometricNormal: Node<'vec3'>): Node<'float'> => {
      const vis = baked.toVar();
      const hasAnyShadowHook = shared.receivesSun
        && (shared.shadowHooks.sunShadowVisibility !== undefined || shared.shadowHooks.smokeShadowVisibility !== undefined);
      if (hasAnyShadowHook) {
        If(noL.greaterThan(0.0).and(vis.greaterThan(MAP_SHADER_CONFIG.minSunVisibility)), () => {
          if (shared.shadowHooks.sunShadowVisibility !== undefined && !isBlended && config.water === null) {
            vis.assign(min(vis, shared.shadowHooks.sunShadowVisibility(vWorldPos, geometricNormal)));
          }
          if (shared.shadowHooks.smokeShadowVisibility !== undefined && !isBlended && config.water === null) {
            vis.mulAssign(shared.shadowHooks.smokeShadowVisibility(vWorldPos));
          }
        });
      }
      return vis;
    };

    const mapPointLighting = (n: Node<'vec3'>): Node<'vec3'> => {
      if (shared.shadowHooks.dynamicPointLighting !== undefined && (config.hasLightmap || config.hasVertexLight)) {
        return shared.shadowHooks.dynamicPointLighting(vWorldPos, n);
      }
      return vec3(0.0);
    };

    const fogCubeNode: CubeTextureNode = config.fogOwnCube ? shared.fog.mapFogCube : shared.localIbl.skyCube;
    const fogTransfer = config.hasFog
      ? (wp: Node<'vec3'>, eye: Node<'vec3'>) => tslMapFogTransfer(wp, eye, shared.fog, fogCubeNode)
      : null;

    const tonemap = (hdr: Node<'vec3'>) => tslMapTonemapOutput(hdr, shared.tonemap);
    const encodeOutput = (color: Node<'vec3'>): Node<'vec3'> =>
      select(shared.tonemap.mapOutputLinear, color, tslLinearToSrgb(color));

    // 3. Water early path
    if (config.water !== null) {
      const shadowSample = config.hasLightmap && shared.lightmap !== null && vLightmapUv !== null
        ? shared.lightmap.shadowMap.sample(vLightmapUv) : null;
      const fragDepth = vClipZW.x.div(max(vClipZW.y, float(1e-6)));
      const waterOut = tslShadeWater({
        water: config.water,
        skyCopy: config.skyCopy,
        opaqueScene: config.waterOpaqueScene,
        worldPos: vWorldPos,
        fragDepth,
        mapUv: vMapUv,
        paint: vPaint ?? vec4(0.0),
        bakedLighting: mapLighting(float(1.0)),
        shadowMapSample: shadowSample,
        sunDirection: shared.sunDirection,
        sunColor: shared.sunColor,
        sunVisibilityFn: mapSunVisibility,
        pointLightingFn: mapPointLighting,
        localLights: config.receivesLocalLights ? shared.localLights : null,
        ...(shared.shadowHooks.localShadowVisibility === undefined ? {} : { localShadowVisibility: shared.shadowHooks.localShadowVisibility }),
        localReflection: config.hasLocalReflection ? {
          sampleLocalReflection: (wp, dir, r) => tslSampleLocalReflection(wp, dir, r, shared.localIbl, { isMapSurface: true }),
          sampleMapSky: (dir, lod) => tslSampleMapSky(dir, lod, shared.localIbl),
          mapHasSky: shared.localIbl.mapHasSky,
          mapSkyMaxLod: shared.localIbl.mapSkyMaxLod,
          skyIntensity: shared.localIbl.skyIntensity,
        } : null,
        fogTransferFn: fogTransfer,
        tonemapFn: tonemap,
        mapOutputLinear: shared.tonemap.mapOutputLinear,
      });
      return vec4(encodeOutput(waterOut.rgb), waterOut.a);
    }

    // 4. Non-cutout depth-only fast exit
    const outFinal = vec4(0.0, 0.0, 0.0, 1.0).toVar();
    if (config.alpha !== MAP_ALPHA_MODE.cutout) {
      If(shared.mapDepthOnly, () => {
        // Leave outFinal = vec4(0)
      });
    }

    // 5. Albedo & multi-layer blending
    const surfaceWeights = vec3(1.0, 0.0, 0.0).toVar();
    const surfacePackedAo = vec3(1.0, 1.0, 1.0).toVar();
    const environmentAoWeights = vec2(0.0, 0.0).toVar();
    const wetHeight = float(0.5).toVar();
    const wetDarkeningStrength = (config.wetness !== null ? config.wetness.wetDarkening.x : float(1.0)).toVar();
    const borderAmount2 = vec2(0.0).toVar();
    const borderAmount3 = vec2(0.0).toVar();
    const layerNormalReplaceMask = vec2(1.0, 1.0).toVar();
    const layerBevelNormal0 = baseNormal.toVar();
    const layerBevelNormal1 = baseNormal.toVar();
    const layerBevelWeight0 = float(0.0).toVar();
    const layerBevelWeight1 = float(0.0).toVar();
    const glassDust = float(1.0).toVar();
    const parallaxEmission = vec3(0.0).toVar();
    const parallaxMask = float(1.0).toVar();

    const diffuseColor = vec4(1.0, 1.0, 1.0, config.opacity).toVar();

    // Helper for layer surface facing normal (used by height blend facing masks)
    const sampleFacingLayerNormal = (layerIdx: 0 | 1, face: Node<'vec3'>): Node<'vec3'> => {
      const layer = config.surface.layers.find((l) => l.index === layerIdx);
      if (layer === undefined || layer.normalNode === null || layer.normalRow0 === null || layer.normalRow1 === null) {
        return face;
      }
      const srcPos = vSourcePosition ?? tslMapToSource(vWorldPos);
      const axis = abs(tslMapToSource(face));
      const p = srcPos.mul(vec3(-1.0, 1.0, -1.0)).div(MAP_SHADER_CONFIG.projectedWorldScale);
      const projUv = select(
        axis.x.greaterThan(axis.y).and(axis.x.greaterThan(axis.z)),
        p.yz,
        select(axis.y.greaterThan(axis.z), p.xz, p.xy),
      );
      const baseUv = layer.normalUvSet === 0 ? projUv : layer.normalUvSet === 2 ? (vSurfaceUv?.zw ?? vec2(0.0)) : (vSurfaceUv?.xy ?? vMapUv);
      const coord = tslSurfaceCoord(baseUv, layer.normalRow0, layer.normalRow1, config.surfaceMotion);
      const frame = tslTangentFrame(coord, face, vWorldPos);
      return frame.mul(tslDecodeDetailNormal(layer.normalNode.sample(coord).rg));
    };

    const composeLayerNormal = (
      face: Node<'vec3'>,
      lower: Node<'vec3'>,
      upper: Node<'vec3'>,
      factors: Node<'vec2'>,
      replaceMask: Node<'float'>,
    ): Node<'vec3'> => {
      const blended = mix(lower, normalize(lower.add(upper).sub(face)), factors.x);
      return mix(blended, upper, factors.y.mul(replaceMask));
    };

    if (config.blend?.kind === MAP_BLEND_KIND.height && vLayerUv01 !== null && vLayerUv23 !== null && vSourcePosition !== null && vVertexPaint !== null) {
      const hb = config.blend;
      const srcDx = dFdx(vSourcePosition);
      const srcDy = dFdy(vSourcePosition);
      const sourceNormal = tslMapToSource(baseNormal);

      const projectedUvAndGrad = (layerIdx: 0 | 1 | 2 | 3) => {
        const toPlane = vec3(-1.0, 1.0, -1.0).div(MAP_SHADER_CONFIG.projectedWorldScale);
        const pos = vSourcePosition.mul(toPlane);
        const across = srcDx.mul(toPlane);
        const down = srcDy.mul(toPlane);
        const facingAxis = abs(sourceNormal);
        const useX = facingAxis.x.greaterThan(facingAxis.y).and(facingAxis.x.greaterThan(facingAxis.z));
        const useY = facingAxis.y.greaterThan(facingAxis.z);
        const baseP = select(useX, pos.yz, select(useY, pos.xz, pos.xy));
        const baseDx = select(useX, across.yz, select(useY, across.xz, across.xy));
        const baseDy = select(useX, down.yz, select(useY, down.xz, down.xy));
        const rowU = hb.layerRowU[layerIdx];
        const rowV = hb.layerRowV[layerIdx];
        return {
          uv: vec2(dot(rowU, vec3(baseP, 1.0)), dot(rowV, vec3(baseP, 1.0))),
          dx: vec2(dot(rowU.xy, baseDx), dot(rowV.xy, baseDx)),
          dy: vec2(dot(rowU.xy, baseDy), dot(rowV.xy, baseDy)),
        };
      };

      const sampleHeightLayerTex = (
        layerIdx: 0 | 1 | 2,
        meshUv: Node<'vec2'>,
      ): { readonly color: Node<'vec4'>; readonly height: Node<'vec4'>; readonly pomUv: Node<'vec2'> } => {
        const colorTex = layerIdx === 0 ? config.mapTex : (hb.layerColors[layerIdx] ?? config.mapTex);
        const slice = hb.heightSlices[layerIdx] ?? -1;
        const heightTex = hb.layerHeights[layerIdx];

        const sampleHGrad = (uvCoord: Node<'vec2'>, gDx: Node<'vec2'>, gDy: Node<'vec2'>): Node<'float'> => {
          if (slice >= 0 && hb.heightArray !== null) {
            return hb.heightArray.sample(uvCoord).depth(int(slice)).grad(gDx, gDy).r;
          }
          return (heightTex ?? config.mapTex).sample(uvCoord).grad(gDx, gDy).r;
        };

        if (hb.layerSet[layerIdx] > 0.5) {
          // Steep POM with binary refinement & distance fade driven by shared mapPomStrength
          const pomUv = tslHeightmapPom({
            uvNode: meshUv,
            worldPosNode: vWorldPos,
            normalWorldNode: baseNormal,
            viewDirWorldNode: viewDir,
            pomStrengthNode: shared.mapPomStrength,
            sampleHeightGrad: sampleHGrad,
            heightScaleNode: abs(hb.heightBand[layerIdx].x),
          });
          const color = colorTex.sample(pomUv);
          const h = slice >= 0 && hb.heightArray !== null
            ? hb.heightArray.sample(pomUv).depth(int(slice))
            : (heightTex ?? config.mapTex).sample(pomUv);
          return { color, height: h, pomUv };
        }
        const proj = projectedUvAndGrad(layerIdx);
        const color = colorTex.sample(proj.uv).grad(proj.dx, proj.dy);
        const h = slice >= 0 && hb.heightArray !== null
          ? hb.heightArray.sample(proj.uv).depth(int(slice)).grad(proj.dx, proj.dy)
          : (heightTex ?? config.mapTex).sample(proj.uv).grad(proj.dx, proj.dy);
        return { color, height: h, pomUv: proj.uv };
      };

      const tintMaskOf = (h: Node<'float'>, layerIdx: 0 | 1 | 2): Node<'float'> =>
        clamp(h.sub(0.5).mul(hb.layerMask[layerIdx].x).add(0.5).mul(hb.layerMask[layerIdx].y), 0.0, 1.0);

      const layerAlbedo = (colorRgb: Node<'vec3'>, tMask: Node<'float'>, layerIdx: 0 | 1 | 2): Node<'vec3'> => {
        const c = vec4(colorRgb, 1.0);
        const row = layerIdx * 3;
        const corrected = vec3(
          dot(hb.correctRows[row]!, c),
          dot(hb.correctRows[row + 1]!, c),
          dot(hb.correctRows[row + 2]!, c),
        );
        const tinted = vec3(
          dot(hb.tintedRows[row]!, c),
          dot(hb.tintedRows[row + 1]!, c),
          dot(hb.tintedRows[row + 2]!, c),
        );
        const albedo = mix(corrected, tinted, tMask);
        const inst = vTint.rgb;
        const amount = hb.modelTintAmount
          .mul(float(1.0).sub(min(min(inst.r, inst.g), inst.b)))
          .mul(tMask)
          .mul(hb.layerMix[layerIdx].w);
        const hue = normalize(max(inst, vec3(0.001)));
        const luma = dot(albedo, LUMA);
        const level = min(luma.div(max(dot(hue, LUMA), float(1e-5))), luma.mul(3.0).mul(max(max(inst.r, inst.g), inst.b)));
        return clamp(mix(albedo, hue.mul(level), amount), 0.0, 1.0);
      };

      const blendHeightSoftness = (hVal: Node<'float'>, coord: Node<'vec2'>, layerIdx: 0 | 1 | 2): Node<'float'> => {
        const x = dFdx(coord).mul(hb.heightResolution[layerIdx]);
        const y = dFdy(coord).mul(hb.heightResolution[layerIdx]);
        const lod = log2(max(float(1.0), max(dot(x, x), dot(y, y)))).mul(0.5);
        return lod.mul(lod)
          .mul(fwidth(hVal).add(MAP_SHADER_CONFIG.heightSoftnessBias))
          .mul(MAP_SHADER_CONFIG.heightSoftnessGain)
          .mul(hb.blendDistanceSoftness);
      };

      const facingMask = (idx: 0 | 1, n: Node<'vec3'>): Node<'float'> => {
        const f = hb.facing[idx];
        const r = hb.facingRange[idx];
        const towards = dot(f.xyz, n);
        const computed = clamp(
          towards.sub(1.0).add(r.x.mul(2.0)).div(max(r.y, float(1e-4)).mul(2.0)).add(0.5),
          0.0,
          1.0,
        );
        return select(f.w.lessThan(0.5), float(1.0), computed);
      };

      const combineLayer = (color: Node<'vec3'>, upper: Node<'vec3'>, weight: Node<'float'>, layerIdx: 1 | 2): Node<'vec3'> => {
        const composite = select(weight.greaterThan(MAP_SHADER_CONFIG.heightBlendWeightCutoff), weight, float(0.0));
        const mixParams = hb.layerMix[layerIdx];
        const overlaid = select(
          mixParams.y.greaterThan(0.0),
          color.mul(mix(vec3(1.0), tslLinearToSrgb(upper).mul(2.0), composite.mul(mixParams.y))),
          color,
        );
        return mix(overlaid, upper, composite.mul(mixParams.z));
      };

      const tintBorder = (
        color: Node<'vec3'>,
        borderCol: Node<'vec4'>,
        amount: Node<'float'>,
        mask: Node<'float'>,
      ): Node<'vec3'> => {
        const { replace, mod2x, hue } = MAP_SHADER_CONFIG.borderTintMode;
        const out = color.toVar();
        If(borderCol.w.greaterThanEqual(0.0).and(amount.greaterThan(0.0)), () => {
          If(borderCol.w.equal(hue), () => {
            const hueVec = normalize(max(borderCol.rgb, vec3(0.001)));
            const luma = dot(color, LUMA);
            const level = min(
              luma.div(max(dot(hueVec, LUMA), float(1e-5))),
              luma.mul(3.0).mul(max(borderCol.r, max(borderCol.g, borderCol.b))),
            );
            out.assign(mix(color, clamp(mix(color, hueVec.mul(level), mask), 0.0, 1.0), amount));
          }).ElseIf(borderCol.w.equal(replace), () => {
            out.assign(mix(color, borderCol.rgb, amount.mul(mask)));
          }).Else(() => {
            const mult = select(borderCol.w.equal(mod2x), float(2.0), float(1.0));
            out.assign(color.mul(mix(vec3(1.0), borderCol.rgb.mul(mult), amount.mul(mask))));
          });
        });
        return out;
      };

      const captureAo = (layerIdx: 0 | 1 | 2, colorSample: Node<'vec4'>, heightSample: Node<'vec4'>) => {
        const layer = config.surface.layers.find((l) => l.index === layerIdx);
        if (layer === undefined || !layer.sampleAo || !layer.occlusionCached) return;
        const src = layer.occlusionSource === SURFACE_OCCLUSION_SOURCE.height ? heightSample : colorSample;
        const ch = selectVec4Channel(src, layer.occlusionChannel);
        if (layerIdx === 0) surfacePackedAo.x.assign(ch);
        else if (layerIdx === 1) surfacePackedAo.y.assign(ch);
        else surfacePackedAo.z.assign(ch);
      };

      const layer1 = sampleHeightLayerTex(0, vLayerUv01.xy);
      const tintMask1 = tintMaskOf(layer1.height.g, 0);
      const albedo1 = layerAlbedo(layer1.color.rgb, tintMask1, 0).toVar();
      captureAo(0, layer1.color, layer1.height);

      if (hb.layerCount === 1) {
        if (config.wetness !== null) {
          wetHeight.assign(tslWetLayerHeight(layer1.height.r, hb.heightBand[0].xy, config.wetness.wetHeightShape, hb.newBlending));
          wetDarkeningStrength.assign(config.wetness.wetDarkening.x);
        }
        const vMask = select(
          hb.layerMask[0].z.equal(0.0),
          tintMask1,
          select(hb.layerMask[0].z.equal(1.0), float(1.0), float(0.0)),
        );
        diffuseColor.mulAssign(vec4(albedo1.mul(mix(vec3(1.0), vVertexPaint, vMask)), layer1.color.a));
      } else {
        const layer2 = sampleHeightLayerTex(1, vLayerUv01.zw);
        const tintMask2Raw = tintMaskOf(layer2.height.g, 1);
        const albedo2 = layerAlbedo(layer2.color.rgb, tintMask2Raw, 1).toVar();
        captureAo(1, layer2.color, layer2.height);

        const layer3 = hb.layerCount === 3 ? sampleHeightLayerTex(2, vLayerUv23.xy) : null;
        const tintMask3Raw = layer3 !== null ? tintMaskOf(layer3.height.g, 2) : float(0.0);
        const albedo3 = (layer3 !== null ? layerAlbedo(layer3.color.rgb, tintMask3Raw, 2) : vec3(0.0)).toVar();
        if (layer3 !== null) captureAo(2, layer3.color, layer3.height);

        const paint = vPaint ?? vec4(0.0, 0.0, 0.0, 1.0);
        const rawPaint2 = clamp(paint.x.mul(MAP_SHADER_CONFIG.paintRemapScale).sub(MAP_SHADER_CONFIG.paintRemapBias), 0.0, 1.0);
        const rawPaint3 = hb.layerCount === 3
          ? clamp(paint.y.mul(MAP_SHADER_CONFIG.paintRemapScale).sub(MAP_SHADER_CONFIG.paintRemapBias), 0.0, 1.0)
          : float(0.0);
        const rawWeightSum = vec3(max(float(1.0).sub(rawPaint2).sub(rawPaint3), float(0.0)), rawPaint2, rawPaint3);
        const heightWeights = normalize(max(rawWeightSum, vec3(1e-6)));
        const distance1 = blendHeightSoftness(layer1.height.r.mul(hb.heightBand[0].x), layer1.pomUv, 0).mul(heightWeights.x);
        const distance2 = distance1.add(blendHeightSoftness(layer2.height.r.mul(hb.heightBand[1].x), layer2.pomUv, 1).mul(heightWeights.y));

        const lowerNormal = baseNormal.toVar();
        if (config.surface.layerSurface !== null) {
          const checkFacing = hb.layerCount === 3
            ? hb.facing[0].w.greaterThanEqual(0.5).or(hb.facing[1].w.greaterThanEqual(0.5))
            : hb.facing[0].w.greaterThanEqual(0.5);
          If(checkFacing, () => {
            lowerNormal.assign(sampleFacingLayerNormal(0, baseNormal));
          });
        }

        const paint2 = rawPaint2.mul(facingMask(0, tslMapToSource(lowerNormal)));
        const baseSoftness2 = max(min(paint.w.add(hb.heightBand[1].z), float(1.0)), float(1e-4)).add(distance1);
        const softness2 = baseSoftness2.add(distance2);

        const distance3 = layer3 !== null
          ? distance2.add(blendHeightSoftness(layer3.height.r.mul(hb.heightBand[2].x), layer3.pomUv, 2).mul(heightWeights.z))
          : float(0.0);
        const softness3 = max(min(paint.w.add(hb.heightBand[2].z), float(1.0)), float(1e-4)).add(distance3);

        const weight2 = float(0.0).toVar();
        const weight3 = float(0.0).toVar();

        const evalThirdLayerFacing = (w2: Node<'float'>): Node<'float'> => {
          const combinedLower = lowerNormal.toVar();
          if (config.surface.layerSurface !== null) {
            If(hb.facing[1].w.greaterThanEqual(0.5).and(w2.greaterThan(MAP_SHADER_CONFIG.heightBlendWeightCutoff)), () => {
              const upper = sampleFacingLayerNormal(1, baseNormal);
              combinedLower.assign(composeLayerNormal(
                baseNormal,
                combinedLower,
                upper,
                config.surface.layerSurface!.composition[0].xy.mul(w2),
                layerNormalReplaceMask.x,
              ));
            });
          }
          return facingMask(1, tslMapToSource(normalize(combinedLower)));
        };

        const applyBevel = (idx: 0 | 1, lift: Node<'float'>, amount: Node<'float'>) => {
          const p = vWorldPos.add(baseNormal.mul(lift));
          const bevel = cross(dFdx(p), dFdy(p));
          const area = dot(bevel, bevel);
          const bn = select(area.greaterThan(0.0), normalize(bevel), baseNormal);
          if (idx === 0) {
            layerBevelNormal0.assign(bn);
            layerBevelWeight0.assign(amount);
          } else {
            layerBevelNormal1.assign(bn);
            layerBevelWeight1.assign(amount);
          }
        };

        const bevelPaint = (pt: Node<'float'>, scale: number) =>
          clamp(pt.mul(scale), 0.0, 1.0).mul(clamp(float(1.0).sub(pt).mul(scale), 0.0, 1.0));

        if (hb.newBlending) {
          const bandWeight = (
            diff: Node<'float'>,
            pt: Node<'float'>,
            rawH: Node<'float'>,
            soft: Node<'float'>,
            maskWithH: Node<'float'>,
          ): Node<'float'> => {
            const quarter = soft.mul(0.25);
            const edge = quarter.add(0.02);
            const crossfadeBase = clamp(diff.div(soft.mul(2.0)).add(0.5), 0.0, 1.0);
            const high = clamp(clamp(pt.add(diff.mul(0.1)).add(0.2), 0.0, 1.0).sub(float(0.98).sub(quarter)).div(edge), 0.0, 1.0);
            const cf1 = mix(crossfadeBase, float(1.0), high);
            const low = clamp(edge.sub(clamp(pt.add(diff.mul(0.05)).sub(0.05), 0.0, 1.0)).div(edge), 0.0, 1.0);
            const cf2 = mix(cf1, float(0.0), low);
            return clamp(cf2.mul(mix(float(0.5), rawH, maskWithH)).mul(2.0), 0.0, 1.0);
          };

          const blendBand = (
            belowSignedRaw: Node<'float'>,
            belowSignedCarry: Node<'float'>,
            belowUnderHeight: Node<'float'>,
            pt: Node<'float'>,
            rawH: Node<'float'>,
            layerIdx: 1 | 2,
            soft: Node<'float'>,
          ) => {
            const wOut = float(0.0).toVar();
            const sRawOut = float(0.0).toVar();
            const sCarryOut = float(0.0).toVar();
            const underOut = belowUnderHeight.toVar();
            const diffOut = float(0.0).toVar();
            If(pt.greaterThan(0.0), () => {
              const signedPaint = pt.mul(2.0).sub(1.0);
              const h = rawH.sub(hb.heightBand[layerIdx].y).mul(hb.heightBand[layerIdx].x).add(signedPaint).add(max(belowSignedRaw, float(0.0)));
              const diff = h.sub(mix(belowSignedCarry, belowUnderHeight, hb.layerMix[layerIdx].x));
              const w = bandWeight(diff, pt, rawH, soft, hb.heightBand[layerIdx].w);
              wOut.assign(w);
              diffOut.assign(diff);
              sRawOut.assign(signedPaint);
              If(w.greaterThan(MAP_SHADER_CONFIG.heightBlendWeightCutoff), () => {
                sCarryOut.assign(signedPaint.mul(w));
                underOut.assign(mix(belowUnderHeight, max(belowUnderHeight, h), w));
              });
            });
            return { weight: wOut, signedRaw: sRawOut, signedCarry: sCarryOut, underHeight: underOut, difference: diffOut };
          };

          const baseUnder = layer1.height.r.sub(hb.heightBand[0].y).mul(hb.heightBand[0].x);
          const second = blendBand(float(0.0), float(0.0), baseUnder, paint2, layer2.height.r, 1, softness2);
          weight2.assign(second.weight);

          const paint3 = layer3 !== null ? rawPaint3.mul(evalThirdLayerFacing(weight2)) : float(0.0);
          const third = layer3 !== null
            ? blendBand(second.signedRaw, second.signedCarry, second.underHeight, paint3, layer3.height.r, 2, softness3)
            : null;
          if (third !== null) weight3.assign(third.weight);

          const scale12 = max(abs(hb.heightBand[0].x), abs(hb.heightBand[1].x));
          const scale123 = max(abs(mix(hb.heightBand[0].x, hb.heightBand[1].x, weight2)), abs(hb.heightBand[2].x));

          if (config.surface.layerSurface?.bevel != null) {
            const bv = config.surface.layerSurface.bevel;
            const runNewBevel = (idx: 0 | 1, pt: Node<'float'>, diff: Node<'float'>, hScale: Node<'float'>, soft: Node<'float'>, w: Node<'float'>) => {
              const shape = bv.shape[idx];
              const curve = bv.curveAndAmount[idx];
              const transition = bevelPaint(pt, MAP_SHADER_CONFIG.newBevelPaintScale);
              If(shape.w.notEqual(0.0).and(shape.x.notEqual(0.0)).and(transition.notEqual(0.0)), () => {
                const spread = transition.mul(shape.x).mul(hScale.mul(0.5).add(0.5));
                const width = transition.mul(soft.add(shape.y));
                const pos = diff.add(shape.z);
                const boundary = float(1.0).sub(smoothstep(spread.sub(width), spread.add(width), abs(pos)));
                const amount = boundary
                  .mul(float(1.0).sub(clamp(width.div(max(abs(shape.x), float(1e-5))).mul(MAP_SHADER_CONFIG.bevelWidthAttenuation), 0.0, 1.0)))
                  .mul(mix(curve.y, curve.z, w));
                const profile = clamp(pos.div(max(spread.add(width), float(1e-5))).mul(0.5).add(0.5), 0.0, 1.0);
                const power = curve.x.mul(curve.x).mul(MAP_SHADER_CONFIG.bevelCurvePowerScale).add(1.0);
                const lift = select(
                  curve.x.greaterThan(0.0),
                  pow(profile, power),
                  float(1.0).sub(pow(float(1.0).sub(profile), power)),
                );
                applyBevel(idx, lift, amount.mul(shape.w));
              });
            };
            runNewBevel(0, paint2, second.difference, scale12, softness2, weight2);
            if (third !== null) runNewBevel(1, paint3, third.difference, scale123, softness3, weight3);
          }

          if (config.borderRoughness !== null) {
            borderAmount2.assign(tslNewBorder(
              config.borderRoughness.borderShape0,
              config.borderRoughness.borderLayer0,
              paint2,
              second.difference,
              scale12,
              softness2,
              weight2,
              mix(float(0.5), layer2.height.r, hb.heightBand[1].w),
              float(1.0),
            ));
            if (third !== null && layer3 !== null) {
              borderAmount3.assign(tslNewBorder(
                config.borderRoughness.borderShape1,
                config.borderRoughness.borderLayer1,
                paint3,
                third.difference,
                scale123,
                softness3,
                weight3,
                mix(float(0.5), layer3.height.r, hb.heightBand[2].w),
                float(1.0),
              ));
            }
          }
        } else {
          // Classic overlapping height bands
          const zero1 = hb.heightBand[0].y.add(distance1.mul(0.5));
          const zero2 = hb.heightBand[1].y.add(distance2.mul(0.5));
          const scale1 = hb.heightBand[0].x.add(baseSoftness2);
          const scale2 = hb.heightBand[1].x.add(softness2);
          const rawSpan2 = hb.heightBand[1].x.sub(softness2);
          const span2 = select(rawSpan2.equal(0.0), float(1e-4), rawSpan2);
          const below = layer1.height.r.sub(zero1).mul(scale1);
          const offset2 = mix(
            zero1.negate().mul(scale1).sub(float(1.0).sub(zero2).mul(scale2)).sub(softness2),
            float(1.0).sub(zero1).mul(scale1).add(zero2.mul(scale2)),
            paint2,
          );
          const above = layer2.height.r.sub(zero2).mul(span2).add(offset2);
          const overlap = max(vec2(below, above).sub(max(below, above)).add(softness2), vec2(0.0));
          weight2.assign(clamp(
            overlap.y.div(overlap.x.add(1e-4).add(overlap.y)).mul(mix(float(0.5), layer2.height.r, hb.heightBand[1].w)).mul(2.0),
            0.0,
            1.0,
          ));
          if (config.surface.layerSurface !== null) {
            layerNormalReplaceMask.x.assign(clamp(zero2.add(above).sub(below), 0.0, 1.0));
          }

          let paint3: Node<'float'> = float(0.0);
          let zero3: Node<'float'> = float(0.0);
          let span3: Node<'float'> = float(1.0);
          let offset3: Node<'float'> = float(0.0);
          if (layer3 !== null) {
            paint3 = rawPaint3.mul(evalThirdLayerFacing(weight2));
            zero3 = hb.heightBand[2].y.add(distance3.mul(0.5));
            const scale3 = hb.heightBand[2].x.add(softness3);
            const rawSpan3 = hb.heightBand[2].x.sub(softness3);
            span3 = select(rawSpan3.equal(0.0), float(1e-4), rawSpan3);
            offset3 = mix(
              zero1.negate().mul(scale1).sub(float(1.0).sub(zero3).mul(scale3)).sub(softness3),
              float(1.0).sub(zero1).mul(scale1).add(zero3.mul(scale3)),
              paint3,
            );
            const above3 = layer3.height.r.sub(zero3).mul(span3).add(offset3);
            const secondVal = layer2.height.r.sub(zero2).mul(span2);
            const lowerVal = select(weight2.greaterThan(0.05), mix(below, secondVal, weight2), below);
            const overlap3 = max(vec3(below, secondVal.add(offset2), above3).sub(max(lowerVal, above3)).add(softness3), vec3(0.0));
            weight3.assign(clamp(
              overlap3.z.div(overlap3.x.add(1e-4).add(overlap3.y).add(overlap3.z)).mul(mix(float(0.5), layer3.height.r, hb.heightBand[2].w)).mul(2.0),
              0.0,
              1.0,
            ));
            if (config.surface.layerSurface !== null) {
              layerNormalReplaceMask.y.assign(clamp(zero3.add(above3).sub(lowerVal), 0.0, 1.0));
            }
          }

          const belowVec2 = vec3(layer1.height.r.sub(zero1), scale1, 0.0);
          const aboveVec2 = vec3(layer2.height.r.sub(zero2), span2, offset2);
          const belowVec3 = layer3 !== null
            ? vec3(
              mix(layer1.height.r.sub(zero1), layer2.height.r.sub(zero2), weight2),
              mix(scale1, span2, weight2),
              select(weight2.greaterThan(0.05), offset2.mul(weight2), float(0.0)),
            )
            : vec3(0.0);
          const aboveVec3 = layer3 !== null ? vec3(layer3.height.r.sub(zero3), span3, offset3) : vec3(0.0);

          if (config.surface.layerSurface?.bevel != null) {
            const bv = config.surface.layerSurface.bevel;
            const runOldBevel = (idx: 0 | 1, pt: Node<'float'>, bVec: Node<'vec3'>, aVec: Node<'vec3'>, soft: Node<'float'>, w: Node<'float'>) => {
              const shape = bv.shape[idx];
              const curve = bv.curveAndAmount[idx];
              If(shape.w.notEqual(0.0), () => {
                const lo = bVec.x.mul(bVec.y.add(shape.y)).add(bVec.z);
                const up = aVec.x.mul(aVec.y.sub(shape.y)).add(aVec.z).add(shape.x);
                const ov = max(vec2(lo, up).sub(max(lo, up)).add(soft).add(shape.y), vec2(0.0));
                const pos = ov.y.div(ov.x.add(ov.y).add(0.001));
                const power = max(float(MAP_SHADER_CONFIG.oldBevelMinPower), curve.x.mul(2.0));
                const rising = pow(smoothstep(0.0, 0.5, pos), power);
                const falling = pow(float(1.0).sub(smoothstep(0.5, 1.0, pos)), power);
                const lift = float(1.0).add(rising).sub(falling).mul(shape.w);
                const amount = smoothstep(0.0, max(float(1e-6), shape.y), pt)
                  .mul(rising).mul(falling).mul(bevelPaint(pt, MAP_SHADER_CONFIG.oldBevelPaintScale))
                  .mul(mix(float(1.0), curve.y, w))
                  .mul(mix(curve.z, float(1.0), w));
                applyBevel(idx, lift, amount);
              });
            };
            runOldBevel(0, paint2, belowVec2, aboveVec2, softness2, weight2);
            if (layer3 !== null) runOldBevel(1, paint3, belowVec3, aboveVec3, softness3, weight3);
          }

          if (config.borderRoughness !== null) {
            borderAmount2.assign(tslOldBorder(
              config.borderRoughness.borderShape0,
              config.borderRoughness.borderLayer0,
              paint2,
              belowVec2,
              aboveVec2,
              softness2,
              mix(float(0.5), layer2.height.r, hb.heightBand[1].w),
              float(1.0),
            ));
            if (layer3 !== null) {
              borderAmount3.assign(tslOldBorder(
                config.borderRoughness.borderShape1,
                config.borderRoughness.borderLayer1,
                paint3,
                belowVec3,
                aboveVec3,
                softness3,
                mix(float(0.5), layer3.height.r, hb.heightBand[2].w),
                float(1.0),
              ));
            }
          }
        }

        const tintMask2 = select(weight2.greaterThan(0.05), tintMask2Raw, layer2.height.g);
        const tintMask3 = layer3 !== null ? select(weight3.greaterThan(0.05), tintMask3Raw, layer3.height.g) : float(0.0);

        if (config.borderRoughness !== null) {
          const tint12 = mix(tintMask1, tintMask2, weight2);
          const borderMask2 = mix(float(1.0), tint12, config.borderRoughness.borderLayer0.z);
          if (hb.borderColor !== null && hb.borderRoughnessEnabled !== null) {
            albedo1.assign(tintBorder(albedo1, hb.borderColor[0], borderAmount2.x, borderMask2));
            albedo2.assign(tintBorder(albedo2, hb.borderColor[0], borderAmount2.y, borderMask2));
            borderAmount2.mulAssign(hb.borderRoughnessEnabled.x);
          }
          borderAmount2.mulAssign(borderMask2);
        }

        const color = combineLayer(albedo1, albedo2, weight2, 1).toVar();
        if (hb.layerCount === 3) {
          if (config.borderRoughness !== null) {
            const tint12 = mix(tintMask1, tintMask2, weight2);
            const borderMask3 = mix(float(1.0), mix(tint12, tintMask3, weight3), config.borderRoughness.borderLayer1.z);
            if (hb.borderColor !== null && hb.borderRoughnessEnabled !== null) {
              color.assign(tintBorder(color, hb.borderColor[1], borderAmount3.x, borderMask3));
              albedo3.assign(tintBorder(albedo3, hb.borderColor[1], borderAmount3.y, borderMask3));
              borderAmount3.mulAssign(hb.borderRoughnessEnabled.y);
            }
            borderAmount3.mulAssign(borderMask3);
          }
          color.assign(combineLayer(color, albedo3, weight3, 2));
        }

        const share2 = weight2.mul(float(1.0).sub(weight3));
        const share1 = clamp(float(1.0).sub(share2).sub(weight3), 0.0, 1.0);

        if (config.wetness !== null) {
          const wh = mix(
            tslWetLayerHeight(layer1.height.r, hb.heightBand[0].xy, config.wetness.wetHeightShape, hb.newBlending),
            tslWetLayerHeight(layer2.height.r, hb.heightBand[1].xy, config.wetness.wetHeightShape, hb.newBlending),
            select(weight2.greaterThan(0.05), weight2, float(0.0)),
          ).toVar();
          const wd = mix(config.wetness.wetDarkening.x, config.wetness.wetDarkening.y, share2.mul(hb.layerMix[1].z)).toVar();
          if (layer3 !== null) {
            wh.assign(mix(
              wh,
              tslWetLayerHeight(layer3.height.r, hb.heightBand[2].xy, config.wetness.wetHeightShape, hb.newBlending),
              select(weight3.greaterThan(0.05), weight3, float(0.0)),
            ));
            wd.assign(mix(wd, config.wetness.wetDarkening.z, weight3.mul(hb.layerMix[2].z)));
          }
          wetHeight.assign(wh);
          wetDarkeningStrength.assign(wd);
        }

        surfaceWeights.assign(vec3(share1, share2, weight3));
        environmentAoWeights.assign(vec2(weight2, weight3));

        if (hb.overlayMap !== null && hb.overlayLayerStrength !== null && hb.overlayMaskStrength !== null && hb.overlayContrast !== null) {
          const ovAmt = (tMask: Node<'float'>, mStr: Node<'float'>, lStr: Node<'float'>, sh: Node<'float'>) => {
            const m = select(mStr.greaterThan(0.0), tMask, float(1.0).sub(tMask));
            return mix(float(1.0), m, abs(mStr)).mul(lStr).mul(sh);
          };
          const amount = ovAmt(tintMask1, hb.overlayMaskStrength.x, hb.overlayLayerStrength.x, share1)
            .add(ovAmt(tintMask2, hb.overlayMaskStrength.y, hb.overlayLayerStrength.y, share2))
            .add(hb.layerCount === 3 ? ovAmt(tintMask3, hb.overlayMaskStrength.z, hb.overlayLayerStrength.z, weight3) : float(0.0));
          const overlayMap = hb.overlayMap;
          const overlaySample = hb.layerSet[3] > 0.5
            ? overlayMap.sample(vLayerUv23.zw).rgb
            : (() => {
              const proj = projectedUvAndGrad(3);
              return overlayMap.sample(proj.uv).grad(proj.dx, proj.dy).rgb;
            })();
          const overlay = overlaySample.mul(2.0).sub(1.0);
          If(amount.greaterThan(0.0), () => {
            const brightness = hb.overlayContrast!.y;
            const darkness = hb.overlayContrast!.x;
            const brightTerm = vec3(1.0).sub(pow(max(vec3(1.0).sub(max(vec3(0.0), overlay)), vec3(1e-9)), vec3(brightness))).mul(brightness);
            const darkTerm = pow(max(vec3(1.0).add(min(vec3(0.0), overlay)), vec3(1e-9)), vec3(darkness)).sub(1.0).mul(darkness);
            const factor = max(vec3(0.0), vec3(1.0).add(brightTerm).add(darkTerm));
            color.mulAssign(mix(vec3(1.0), factor, amount));
          });
        }

        const masked = tintMask1.mul(share1).add(tintMask2.mul(share2)).add(hb.layerCount === 3 ? tintMask3.mul(weight3) : float(0.0));
        const unmasked = step(0.5, hb.layerMask[0].z).mul(share1)
          .add(step(0.5, hb.layerMask[1].z).mul(share2))
          .add(hb.layerCount === 3 ? step(0.5, hb.layerMask[2].z).mul(weight3) : float(0.0));
        const enabled = step(hb.layerMask[0].z, 1.5).mul(share1).add(step(hb.layerMask[1].z, 1.5).mul(share2));
        const vertexMaskBase = clamp(unmasked.add(masked), 0.0, 1.0).mul(enabled);
        const vertexMask = hb.layerCount === 3
          ? vertexMaskBase.add(step(hb.layerMask[2].z, 1.5).mul(weight3))
          : vertexMaskBase;
        diffuseColor.mulAssign(vec4(color.mul(mix(vec3(1.0), vVertexPaint, clamp(vertexMask, 0.0, 1.0))), layer1.color.a));
      }
    } else if (config.blend?.kind === MAP_BLEND_KIND.mask && vLayerUv01 !== null && vLayerUv23 !== null) {
      const mb = config.blend;
      const color1 = config.mapTex.sample(vLayerUv01.xy);
      const color2 = mb.layerColor2.sample(vLayerUv01.zw);
      const first = color1.rgb.mul(mb.tint1).toVar();
      const second = color2.rgb.mul(mb.tint2);
      const l0 = config.surface.layers.find((l) => l.index === 0);
      if (l0?.sampleAo && l0.occlusionCached) surfacePackedAo.x.assign(color1.a);
      const l1 = config.surface.layers.find((l) => l.index === 1);
      if (l1?.sampleAo && l1.occlusionCached) surfacePackedAo.y.assign(color2.a);

      const paint = vPaint ?? vec4(0.0, 0.0, 0.0, 1.0);
      const factor = paint.x.toVar();
      if (mb.mask !== null) {
        const texel = mb.mask.blendMask.sample(vLayerUv23.xy);
        const mask = dot(texel, mb.mask.maskChannel);
        const softness = max(
          mb.mask.maskSoftness.x.add(mb.mask.maskSoftness.y.mul(texel.r))
            .add(mb.mask.maskSoftness.z.mul(max(paint.a, float(MAP_SHADER_CONFIG.maskSoftnessMinPaintAlpha)))),
          float(1e-4),
        );
        const modFn = (pt: Node<'float'>, mk: Node<'float'>, sf: Node<'float'>) =>
          smoothstep(max(float(0.0), mk.sub(sf)), min(float(1.0), mk.add(sf)), pt);
        factor.assign(modFn(paint.x, mask, softness));
        const edge = modFn(clamp(paint.x.add(mb.mask.border.x), 0.0, 1.0), mask, max(mb.mask.border.y, float(1e-4)));
        first.mulAssign(mix(vec3(1.0), mb.mask.borderTint, float(1.0).sub(abs(edge.mul(2.0).sub(1.0))).mul(mb.mask.border.z)));
      }
      surfaceWeights.assign(vec3(float(1.0).sub(factor), factor, 0.0));
      diffuseColor.mulAssign(vec4(mix(first, second, factor), color1.a));
    } else if (config.twoTexture !== null && vLayerUv01 !== null) {
      diffuseColor.mulAssign(config.mapTex.sample(vLayerUv01.xy).mul(config.twoTexture.mapSecondTexture.sample(vLayerUv01.zw)));
    } else {
      const sampled = config.mapTex.sample(vMapUv);
      diffuseColor.mulAssign(sampled);
      if (config.glass !== null) {
        glassDust.assign(diffuseColor.a);
      }
      if (config.parallax !== null) {
        const l0 = config.surface.layers.find((l) => l.index === 0);
        const pResult = tslMapParallax(
          diffuseColor.rgb,
          vMapUv,
          vSurfaceUv?.xy ?? vMapUv,
          baseNormal,
          vWorldPos,
          viewDir,
          config.parallax,
          l0?.normalNode != null && l0.normalRow0 !== null && l0.normalRow1 !== null
            ? {
              normalNode: l0.normalNode,
              row0: l0.normalRow0,
              row1: l0.normalRow1,
              surfaceMotion: config.surfaceMotion,
            }
            : null,
        );
        diffuseColor.rgb.assign(pResult.color);
        parallaxEmission.assign(pResult.emission);
        parallaxMask.assign(pResult.mask);
      }
      const l0 = config.surface.layers.find((l) => l.index === 0);
      if (l0?.sampleAo && l0.occlusionCached) surfacePackedAo.x.assign(sampled.a);
    }

    // 6. Cutout alpha test & alpha-to-coverage
    let sampleCoverage: Node<'float'> = float(1.0);
    if (config.alpha === MAP_ALPHA_MODE.cutout) {
      sampleCoverage = tslMapAlphaTest({
        mapTexNode: config.mapTex,
        mapUvNode: vMapUv,
        coverageUvNode: vLayerUv01 !== null ? vLayerUv01.xy : vMapUv,
        diffuseAlphaNode: diffuseColor.a,
        alphaTestNode: config.alphaTest,
        mapDepthOnlyNode: shared.mapDepthOnly,
        mipUniforms: config.mipCoverage,
        foliageSurface: config.surface.foliageShading.isFoliage,
        alphaToCoverage: config.alphaToCoverage,
        alphaEdgeStrengthNode: config.alphaEdgeStrength,
      });
    }

    // 7. Tint & Decal
    if (!isHeight && config.glass === null) {
      diffuseColor.rgb.mulAssign(mapTint(isMask && vLayerUv01 !== null ? vLayerUv01.xy : vMapUv));
    }
    if (isBlended) {
      diffuseColor.a.mulAssign(vTint.a);
    }
    if (config.blend?.kind === MAP_BLEND_KIND.decal && vDecalUv !== null) {
      const decal = config.blend.decalMap.sample(vDecalUv);
      diffuseColor.rgb.assign(mix(
        mix(diffuseColor.rgb, decal.rgb, decal.a),
        diffuseColor.rgb.mul(decal.rgb),
        config.blend.decalMultiply,
      ));
    }

    // 8. Surface shading
    const outgoingLight = diffuseColor.rgb.toVar();
    const glassNormal = baseNormal.toVar();
    const glassPaneRoughness = (config.glass !== null ? config.glass.mapGlassRoughness : float(0.0)).toVar();

    if (isModulate) {
      outgoingLight.assign(mix(vec3(modulateNeutral), outgoingLight, diffuseColor.a));
    } else {
      if (config.hasLightmap || config.hasVertexLight || config.receivesLocalLights) {
        const metalness = (() => {
          if (config.metalness === null) return float(0.0);
          const m = config.metalness.fromTextureAlpha ? diffuseColor.a : config.metalness.value;
          return config.parallax !== null ? m.mul(parallaxMask) : m;
        })();

        const brdfSource = config.useEnvironmentBrdf
          ? (config.packEnvironmentBrdf && shared.mapIblBrdfStart !== null
            ? { kind: MAP_BRDF_SOURCE_KIND.packed, lookup: shared.localIbl.mapIblLookup, start: shared.mapIblBrdfStart }
            : shared.mapBrdf !== null
              ? { kind: MAP_BRDF_SOURCE_KIND.texture, mapBrdf: shared.mapBrdf }
              : null)
          : null;

        const localReflectionCallbacks = config.hasLocalReflection ? {
          sampleLocalReflection: (wp: Node<'vec3'>, ray: Node<'vec3'>, r: Node<'float'>) =>
            tslSampleLocalReflection(wp, ray, r, shared.localIbl, { isMapSurface: true, wetness: config.wetness !== null }),
          sampleSurfaceReflection: (
            pos: Node<'vec3'>,
            ray: Node<'vec3'>,
            n: Node<'vec3'>,
            r: Node<'float'>,
            m: Node<'float'>,
            irr: Node<'vec3'>,
          ) => tslSampleSurfaceReflection(pos, ray, n, r, m, irr, shared.localIbl, {
            hasLightmap: config.hasLightmap,
            wetness: config.wetness !== null,
          }),
          environmentBrdf: brdfSource !== null
            ? (f0: Node<'vec3'>, noV: Node<'float'>, r: Node<'float'>) => tslMapEnvironmentBrdf(f0, noV, r, brdfSource)
            : null,
          environmentFresnel: tslMapEnvironmentFresnel,
          specularDirection: tslMapSpecularDirection,
        } : null;

        const shadowMapSample = config.hasLightmap && shared.lightmap !== null && vLightmapUv !== null
          ? shared.lightmap.shadowMap.sample(vLightmapUv) : null;

        if (config.surface.surfaceLayerCount > 0 || config.wetness !== null) {
          const sampleWetWaves = config.wetness !== null
            ? (uvCoord: Node<'vec2'>) => {
              if (config.packWetWaves && shared.wetWavesRegion !== null) {
                return tslSamplePackedWetWaves(uvCoord, shared.wetWavesRegion, (idx) => tslMapIblEntry(shared.localIbl.mapIblLookup, idx));
              }
              return config.wetness!.wetWaves!.sample(uvCoord);
            }
            : null;

          const layerSurfaceCombine = config.surface.layerSurface !== null
            ? (
              index: number,
              face: Node<'vec3'>,
              upperNormal: Node<'vec3'>,
              upperRoughness: Node<'float'>,
              lowerNormalIn: Node<'vec3'>,
              lowerRoughnessIn: Node<'float'>,
            ) => {
              const lowerN = lowerNormalIn.toVar();
              const lowerR = lowerRoughnessIn.toVar();
              const upperR = upperRoughness.toVar();
              const w = index === 0 ? environmentAoWeights.x : environmentAoWeights.y;

              if (config.surface.layerSurface!.bevel !== null) {
                const bvW = index === 0 ? layerBevelWeight0 : layerBevelWeight1;
                const bvN = index === 0 ? layerBevelNormal0 : layerBevelNormal1;
                If(bvW.notEqual(0.0), () => {
                  lowerN.assign(normalize(lowerN.add(normalize(mix(face, bvN, bvW))).sub(face)));
                });
              }
              if (config.borderRoughness !== null) {
                const bAmt = index === 0 ? borderAmount2 : borderAmount3;
                const bShape = index === 0 ? config.borderRoughness.borderShape0 : config.borderRoughness.borderShape1;
                lowerR.assign(mix(lowerR, bShape.x, bAmt.x));
                upperR.assign(mix(upperR, bShape.x, bAmt.y));
              }
              If(w.greaterThan(MAP_SHADER_CONFIG.heightBlendWeightCutoff), () => {
                const mixFactors = config.surface.layerSurface!.composition[index]!.mul(w);
                const rMask = index === 0 ? layerNormalReplaceMask.x : layerNormalReplaceMask.y;
                lowerN.assign(composeLayerNormal(face, lowerN, upperNormal, mixFactors.xy, rMask));
                lowerR.mulAssign(float(1.0).add(mixFactors.z.mul(2.0).mul(upperR.sub(lowerR))));
                lowerR.assign(mix(lowerR, upperR, mixFactors.w));
              });
              return { normal: lowerN, roughness: lowerR };
            }
            : null;

          const sampleLayerOcclusion = (layerIdx: number, uvCoord: Node<'vec2'>): Node<'vec4'> => {
            const layer = config.surface.layers.find((l) => l.index === layerIdx);
            if (layer?.occlusionSource === SURFACE_OCCLUSION_SOURCE.height && config.blend?.kind === MAP_BLEND_KIND.height) {
              const slice = config.blend.heightSlices[layerIdx] ?? -1;
              if (slice >= 0 && config.blend.heightArray !== null) {
                return config.blend.heightArray.sample(uvCoord).depth(int(slice));
              }
              return (config.blend.layerHeights[layerIdx] ?? config.mapTex).sample(uvCoord);
            }
            if (layer?.occlusionSource === SURFACE_OCCLUSION_SOURCE.color) {
              if (layerIdx === 0) return config.mapTex.sample(uvCoord);
              if (config.blend?.kind === MAP_BLEND_KIND.height) return (config.blend.layerColors[layerIdx] ?? config.mapTex).sample(uvCoord);
              if (config.blend?.kind === MAP_BLEND_KIND.mask) return config.blend.layerColor2.sample(uvCoord);
            }
            return config.mapTex.sample(uvCoord);
          };

          const shaded = tslShadeMappedSurface({
            surface: config.surface,
            albedo: outgoingLight,
            normal: baseNormal,
            metalness,
            worldPos: vWorldPos,
            viewDir,
            sourcePosition: vSourcePosition,
            mapUv: vMapUv,
            surfaceUv: vSurfaceUv ?? vec4(vMapUv, vec2(0.0)),
            tint: vTint,
            paint: vPaint,
            surfaceWeights,
            surfacePackedAo,
            environmentAoWeights,
            mapReflectance: config.mapReflectance,
            surfaceMotion: config.surfaceMotion,
            materialTime: shared.mapMaterialTime,
            pomStrength: shared.mapPomStrength,
            wetness: config.wetness,
            wetNewBlending: config.blend?.kind === MAP_BLEND_KIND.height ? config.blend.newBlending : false,
            wetHeightInit: wetHeight,
            wetDarkeningInit: wetDarkeningStrength,
            sampleWetWaves,
            borderRoughness: config.borderRoughness,
            borderAmount2,
            borderAmount3,
            layerSurfaceCombine,
            sampleLayerOcclusion,
            directionalMap: config.hasDirectionalLightmap ? (shared.lightmap?.directionalMap ?? null) : null,
            lightmapUv: vLightmapUv,
            mapLightingFn: mapLighting,
            pixelProbeLightFn: pixelProbeLight,
            pixelProbes: config.hasPixelProbes ? shared.foliageProbes : null,
            sunDirection: shared.sunDirection,
            sunColor: shared.sunColor,
            sunVisibilityFn: mapSunVisibility,
            pointLightingFn: mapPointLighting,
            foliageHeightAlpha: vFoliageHeightAlpha,
            keepBackfaceNormal: config.keepBackfaceNormal,
            specularAA: config.specularAA,
            isGlass: config.glass !== null,
            glassRoughness: config.glass?.mapGlassRoughness ?? null,
            localReflection: localReflectionCallbacks,
            localLights: config.receivesLocalLights ? shared.localLights : null,
            shadowMapSample,
            ...(shared.shadowHooks.localShadowVisibility === undefined ? {} : { localShadowVisibility: shared.shadowHooks.localShadowVisibility }),
          });
          outgoingLight.assign(shaded.color);
          glassNormal.assign(shaded.glassNormal);
          glassPaneRoughness.assign(shaded.glassPaneRoughness);
        } else {
          // Simple lit surface (no surface normal/AO layers and no wetness)
          const light = mapSurfaceLighting(baseNormal).toVar();
          const foliageLighting = config.surface.foliageShading.isFoliage
            ? tslFoliageVertexResponse(vFoliageHeightAlpha, config.surface.foliageShading.vertexLighting)
            : null;
          if (foliageLighting !== null) {
            light.rgb.mulAssign(foliageLighting.x);
            outgoingLight.mulAssign(foliageLighting.y);
          }
          const lambert = max(dot(baseNormal, shared.sunDirection), float(0.0));
          const sunVisibility = mapSunVisibility(light.a, lambert, baseNormal);
          const pointLight = mapPointLighting(baseNormal);

          if (config.metalness !== null && localReflectionCallbacks !== null) {
            const f0 = mix(vec3(config.mapReflectance), outgoingLight, metalness);
            const noV = dot(viewDir, baseNormal);
            const single = vec3(0.0).toVar();
            const multi = vec3(0.0).toVar();
            const ray = vec3(0.0).toVar();
            const defaultRoughness = float(MAP_SHADER_CONFIG.defaultSimpleRoughness);
            if (localReflectionCallbacks.environmentBrdf !== null) {
              const brdf = localReflectionCallbacks.environmentBrdf(f0, noV, defaultRoughness);
              single.assign(brdf.single);
              multi.assign(brdf.multi);
              ray.assign(localReflectionCallbacks.specularDirection(baseNormal, viewDir, defaultRoughness));
            } else {
              single.assign(localReflectionCallbacks.environmentFresnel(f0, noV, defaultRoughness));
              ray.assign(reflect(viewDir.negate(), baseNormal));
            }
            const reflection = localReflectionCallbacks.sampleSurfaceReflection(
              vWorldPos, ray, baseNormal, defaultRoughness, metalness, light.rgb,
            );
            outgoingLight.assign(
              outgoingLight.mul(float(1.0).sub(metalness))
                .mul(max(vec3(1.0).sub(single).sub(multi), vec3(0.0)).mul(light.rgb).add(shared.sunColor.mul(lambert.mul(sunVisibility))).add(pointLight))
                .add(single.mul(reflection))
                .add(multi.mul(light.rgb)),
            );
          } else {
            outgoingLight.mulAssign(light.rgb.add(shared.sunColor.mul(lambert.mul(sunVisibility))).add(pointLight));
          }

          const localTransmitted = vec3(0.0).toVar();
          const activeLocalLights = shared.localLights;
          if (config.receivesLocalLights && activeLocalLights !== null) {
            If(activeLocalLights.mapLocalLightCount.greaterThan(int(0)), () => {
              const localDiffuseBase = diffuseColor.rgb.mul(float(1.0).sub(metalness));
              const localDiffuse = foliageLighting !== null ? localDiffuseBase.mul(foliageLighting.y) : localDiffuseBase;
              const f0 = mix(vec3(config.mapReflectance), diffuseColor.rgb, metalness);
              const local = tslBakedLocalLightsDetailed(
                vWorldPos,
                baseNormal,
                float(MAP_SHADER_CONFIG.defaultSimpleRoughness),
                f0,
                activeLocalLights,
                shared.shadowHooks.localShadowVisibility,
                {
                  viewDirectionNode: viewDir,
                  directShadowMaskNode: shadowMapSample ?? vec4(0.0),
                  ...(config.surface.foliageShading.transmissive !== null ? { transmissiveNormalNode: baseNormal } : {}),
                },
              );
              outgoingLight.addAssign(localDiffuse.mul(local.diffuse).add(local.specular));
              if (config.surface.foliageShading.transmissive !== null) {
                localTransmitted.assign(local.transmitted);
              }
            });
          }

          if (config.surface.foliageShading.transmissive !== null) {
            outgoingLight.addAssign(tslFoliageTransmission({
              transmissive: config.surface.foliageShading.transmissive,
              albedo: diffuseColor.rgb,
              mapUv: vMapUv,
              tint: vTint,
              normal: baseNormal,
              worldPos: vWorldPos,
              bakedSun: light.a,
              localLight: localTransmitted,
              sunDirection: shared.sunDirection,
              sunColor: shared.sunColor,
              sunVisibilityFn: mapSunVisibility,
              pixelProbes: config.hasPixelProbes ? shared.foliageProbes : null,
            }));
          }
        }
      }

      if (config.surface.selfIllum !== null) {
        outgoingLight.addAssign(tslSelfIllumination(
          config.surface.selfIllum,
          diffuseColor.rgb,
          vSelfIllumUv ?? vMapUv,
          shared.mapMaterialTime,
        ));
      }
      if (config.parallax !== null) {
        outgoingLight.addAssign(parallaxEmission.mul(mapTint(vMapUv)));
      }
    }

    // 9. Final glass vs standard/modulate output
    if (config.glass !== null) {
      const facingOpacity = mix(
        config.glass.mapGlassOpacity.x,
        config.glass.mapGlassOpacity.y,
        clamp(glassDust.mul(vTint.a), 0.0, 1.0),
      );
      const noV = clamp(dot(glassNormal, viewDir), 0.0, 1.0);
      const fresnel = mix(
        float(MAP_SHADER_CONFIG.glassDielectricF0),
        float(1.0),
        pow(float(1.0).sub(max(noV, float(0.0))), float(MAP_SHADER_CONFIG.glassFresnelExponent)),
      );
      const geometric = max(float(0.0), dot(viewDir, baseNormal));
      const glassTint = config.glass.mapGlassTint.sample(vMapUv).rgb.mul(vTint.rgb);
      const transmitted = tslGlassTransmission(glassTint, noV, geometric, facingOpacity);
      const noL = dot(glassNormal, shared.sunDirection);
      const glassSunVis = mapSunVisibility(mapSurfaceLighting(glassNormal).a, max(noL, float(0.0)), glassNormal);
      const surfaceCol = outgoingLight.mul(facingOpacity)
        .add(tslGlassSunReflection(glassNormal, viewDir, noV, glassPaneRoughness, shared.sunDirection, shared.sunColor, glassSunVis))
        .add(tslGlassAdditiveTint(glassTint, transmitted.rgb, facingOpacity, outgoingLight))
        .toVar();
      if (config.hasLocalReflection) {
        surfaceCol.addAssign(
          tslSampleSurfaceReflection(
            vWorldPos,
            reflect(viewDir.negate(), glassNormal),
            glassNormal,
            glassPaneRoughness,
            float(0.0),
            mapSurfaceLighting(glassNormal).rgb,
            shared.localIbl,
            { hasLightmap: config.hasLightmap, wetness: false },
          ).mul(fresnel),
        );
      }
      if (fogTransfer !== null) {
        const fog = fogTransfer(vWorldPos, cameraPosition);
        surfaceCol.assign(surfaceCol.mul(fog.a).add(fog.rgb.mul(float(1.0).sub(transmitted.w))));
      }
      const alpha = max(float(1.0).sub(transmitted.w), float(0.0));
      const outAlpha = select(
        shared.tonemap.mapOutputLinear,
        alpha,
        float(1.0).sub(pow(max(float(1.0).sub(alpha), float(0.0)), float(MAP_SHADER_CONFIG.srgbInvGamma))),
      );
      const outRgb = encodeOutput(tonemap(surfaceCol.div(max(alpha, float(1e-6)))));
      outFinal.assign(vec4(outRgb, outAlpha));
    } else {
      if (fogTransfer !== null) {
        const fog = fogTransfer(vWorldPos, cameraPosition);
        if (isModulate) {
          outgoingLight.assign(mix(vec3(modulateNeutral), outgoingLight, fog.a));
        } else if (isAdditiveFog) {
          outgoingLight.mulAssign(fog.a);
        } else {
          outgoingLight.assign(outgoingLight.mul(fog.a).add(fog.rgb));
        }
      }
      let outRgb: Node<'vec3'>;
      if (config.alpha === MAP_ALPHA_MODE.mod2x) {
        outRgb = select(
          shared.tonemap.mapOutputLinear,
          outgoingLight,
          tslLinearToSrgb(outgoingLight.mul(2.0)).mul(0.5),
        );
      } else if (config.alpha === MAP_ALPHA_MODE.multiply) {
        outRgb = encodeOutput(outgoingLight);
      } else {
        outRgb = encodeOutput(tonemap(outgoingLight));
      }
      const outAlpha = config.alpha === MAP_ALPHA_MODE.cutout && config.alphaToCoverage ? sampleCoverage : diffuseColor.a;
      outFinal.assign(vec4(outRgb, outAlpha));
    }

    return select(shared.mapDepthOnly, vec4(0.0, 0.0, 0.0, 1.0), outFinal);
  })();

  return { vertexNode, fragmentNode };
}

/** Builds the rotation-only far-plane 2D sky backdrop material TSL nodes. */
export function tslBuildBackdropMaterialNodes(
  tonemap: MapTonemapUniforms,
  sky: MapSkyUniforms,
  fog: { readonly uniforms: MapFogUniforms; readonly ownCube: boolean } | null,
): { readonly vertexNode: Node<'vec4'>; readonly fragmentNode: Node<'vec4'> } {
  const vDirection = varyingProperty('vec3', 'vBackdropDirection');

  const vertexNode = Fn(() => {
    vDirection.assign(positionLocal);
    const viewDir = cameraViewMatrix.mul(vec4(positionLocal, 0.0)).xyz;
    const clip = cameraProjectionMatrix.mul(vec4(viewDir, 1.0));
    // Place on the far plane (z = w) in WebGPU clip space [0, 1] -> z = w.
    return vec4(clip.x, clip.y, clip.w, clip.w);
  })();

  const fragmentNode = Fn(() => {
    const direction = normalize(vDirection);
    const colour = tslSkyBackdropRadiance(direction, sky).toVar();
    if (fog !== null) {
      const eye = fog.uniforms.mapSkyAtmosphereEye;
      const horizon = eye.add(direction.mul(fog.uniforms.mapHorizonFogDistance));
      const cubeNode = fog.ownCube ? fog.uniforms.mapFogCube : sky.skyCube;
      const transfer = tslMapFogTransfer(horizon, eye, fog.uniforms, cubeNode);
      colour.assign(colour.mul(transfer.a).add(transfer.rgb));
    }
    const mapped = tslMapTonemapOutput(colour, tonemap);
    const encoded = select(tonemap.mapOutputLinear, mapped, tslLinearToSrgb(mapped));
    return vec4(encoded, 1.0);
  })();

  return { vertexNode, fragmentNode };
}

/** Utility for creating a uniformArray of Vector2/Vector4 entries cleanly. */
export function createVector4UniformArray(values: readonly Vector4[]): UniformArrayNode<'vec4'> {
  return uniformArray(Array.from(values), 'vec4');
}

export function createVector2UniformArray(values: readonly Vector2[]): UniformArrayNode<'vec2'> {
  return uniformArray(Array.from(values), 'vec2');
}

export { mat3, modelViewMatrix, transpose };
