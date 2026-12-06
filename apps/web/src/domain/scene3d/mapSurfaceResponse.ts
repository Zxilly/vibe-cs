import { RedFormat, Vector2, Vector3, Vector4, type Data3DTexture, type Texture } from 'three';
import {
  Break, If, Loop, abs, cameraPosition, clamp, cross, dFdx, dFdy, dot, exp2, faceDirection, float,
  int, inverseSqrt, length, max, min, mix, normalize, pow, reflect, select,
  smoothstep, sqrt, texture, texture3D, transpose, uniform, vec2, vec3, vec4,
} from 'three/tsl';
import type { Node, TextureNode, UniformNode } from 'three/webgpu';

import type { MapBatch, MapDetail, MapMaterial, MapUvSet } from '../../data/mapSceneBinary';
import type { DirectionalActorProbeUniforms } from './mapActorProbes';
import {
  bindFoliageShading, tslFoliageReflection, tslFoliageRoughness, tslFoliageSunSpecular,
  tslFoliageTransmission, tslFoliageVertexResponse, type FoliageShadingBindings,
} from './mapFoliageShading';
import { FOLIAGE_WIND_MODE, type FoliageWindUniforms } from './mapFoliageWindShader';
import {
  tslBakedLocalLightsDetailed, type BakedLocalLightUniforms, type LocalShadowVisibilityFn,
} from './mapLocalLights';
import {
  WATER_SHADER_KIND, type WaterCausticsUniforms, type WaterDebrisNormalUniforms, type WaterFoamUniforms,
} from './mapWaterShader';
import {
  tslApplyMapWetness, tslBorderRoughness, tslPuddleDiffuse, tslWetLayerHeight,
  type BorderRoughnessBindings, type WetnessBindings,
} from './mapWetness';
import { tslLinearToSrgb, tslTangentFrame } from './tslCommon';

export const SURFACE_OCCLUSION_SOURCE = {
  own: 'own',
  color: 'color',
  height: 'height',
} as const;
export type SurfaceOcclusionSource = (typeof SURFACE_OCCLUSION_SOURCE)[keyof typeof SURFACE_OCCLUSION_SOURCE];

export const SURFACE_CHANNEL = {
  r: 'r',
  g: 'g',
  b: 'b',
  a: 'a',
} as const;
export type SurfaceChannel = (typeof SURFACE_CHANNEL)[keyof typeof SURFACE_CHANNEL];

export const SURFACE_UV_SET = {
  projected: 0,
  primary: 1,
  secondary: 2,
} as const satisfies Record<string, MapUvSet>;

const DETAIL_MODE_ID = {
  environment: 0,
  mod2x: 1,
  overlay: 2,
  normal: 2,
  overlayNormal: 2,
  lightmapped: 3,
} as const satisfies Record<MapDetail['mode'], 0 | 1 | 2 | 3>;
export type SurfaceDetailModeId = (typeof DETAIL_MODE_ID)[keyof typeof DETAIL_MODE_ID];

export const POM_CONFIG = {
  defaultMaxDepthScale: 0.035,
  defaultFadeStart: 280.0,
  defaultFadeEnd: 900.0,
  minEffectiveStrength: 0.001,
  minNoV: 0.18,
  minQualityFactor: 0.65,
  minLayers: 4.0,
  steepLayers: 12.0,
  shallowLayers: 6.0,
  maxLinearSteps: 12,
  binaryRefinementSteps: 4,
} as const;

const SURFACE_SHADING_CONFIG = {
  defaultFoliageWindDirection: [0, -1, 0] as const,
  defaultFoliageWindStrength: 0.5,
  defaultAoLevels: [0, 1, 1] as const,
  defaultAoBlend: [0, 1] as const,
  defaultLayerComposition: [0, 1, 0, 1] as const,
  defaultBevelShape: [0, 1, 0, 0] as const,
  defaultBevelCurve: [0, 0, 0] as const,
  directionalLightmapMinZ: 0.0872,
  ggxMinAlpha: 1e-4,
  ggxDistributionCap: 453.5,
  smithRoughnessScale: 0.125,
  smithVisibilityFactor: 0.25,
  smithMinDenom: 1e-4,
  fresnelExponent: 5.0,
  octahedralCenterBias: 256.0 / 255.0,
  projectedWorldScale: 64.0,
  projectedWeightBias: 0.5773,
  projectedWeightGain: 2.3657441,
  detailOverlayScale: 0.9961,
  detailMod2xScale: 1.9922,
  gamma22: 2.2,
  srgbThreshold: 0.04045,
  srgbSlope: 12.92,
  srgbOffset: 0.055,
  srgbScale: 1.055,
  srgbExponent: 2.4,
  parallaxMinNoV: 0.025,
  parallaxShiftExponent: -0.3,
  blendWeightCutoff: 0.05,
  layerSlopeAxisDivisor: 128.0,
  defaultLocalRoughness: 0.5,
  specularAaVarianceScale: 0.25,
  specularAaMaxVariance: 0.18,
  minSpecularWeight: 0.001,
} as const;

export function selectVec4Channel(sampled: Node<'vec4'>, channel: SurfaceChannel): Node<'float'> {
  if (channel === SURFACE_CHANNEL.r) return sampled.r;
  if (channel === SURFACE_CHANNEL.g) return sampled.g;
  if (channel === SURFACE_CHANNEL.b) return sampled.b;
  return sampled.a;
}

export interface SelfIllumBindings {
  readonly useSecondaryUv: boolean;
  readonly maskRedOnly: boolean;
  readonly maskTexture: Texture;
  readonly mask: TextureNode;
  readonly tint: UniformNode<'vec3', Vector3>;
  readonly levels: UniformNode<'vec3', Vector3>; // albedo factor, scale, brightness in stops
  readonly scroll: UniformNode<'vec2', Vector2>;
}

export interface WaterEffectsBindings {
  readonly foam: WaterFoamUniforms | null;
  readonly debrisNormal: WaterDebrisNormalUniforms | null;
  readonly caustics: WaterCausticsUniforms | null;
}

export interface EnvironmentAoBindings {
  readonly levels: readonly [UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>];
  readonly blend: readonly [UniformNode<'vec2', Vector2>, UniformNode<'vec2', Vector2>];
}

export interface LayerBevelBindings {
  readonly shape: readonly [UniformNode<'vec4', Vector4>, UniformNode<'vec4', Vector4>];
  readonly curveAndAmount: readonly [UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>];
  readonly shapeValues: readonly number[];
  readonly curveValues: readonly number[];
}

export interface LayerSurfaceBindings {
  readonly composition: readonly [UniformNode<'vec4', Vector4>, UniformNode<'vec4', Vector4>];
  readonly compositionValues: readonly number[];
  readonly bevel: LayerBevelBindings | null;
}

export interface SurfaceLayerBinding {
  readonly index: number;
  readonly normalTexture: Texture | null;
  readonly normalNode: TextureNode | null;
  readonly normalUvSet: 0 | 1 | 2;
  readonly normalRow0: UniformNode<'vec3', Vector3> | null;
  readonly normalRow1: UniformNode<'vec3', Vector3> | null;
  readonly normalUvValues: readonly number[] | null;
  readonly sampleAo: boolean;
  readonly occlusionTexture: Texture | null;
  readonly occlusionNode: TextureNode | null;
  readonly occlusionSource: SurfaceOcclusionSource;
  readonly occlusionCached: boolean;
  readonly occlusionChannel: SurfaceChannel;
  readonly occlusionUvSet: MapUvSet;
  readonly aoRow0: UniformNode<'vec3', Vector3> | null;
  readonly aoRow1: UniformNode<'vec3', Vector3> | null;
}

export interface SurfaceDetailBinding {
  readonly layer: number;
  readonly mode: SurfaceDetailModeId; // 0 environment, 1 mod2x, 2 overlay/normal, 3 lightmapped
  readonly colorTexture: Texture | null;
  readonly colorNode: TextureNode | null;
  readonly normalTexture: Texture | null;
  readonly normalNode: TextureNode | null;
  readonly maskTexture: Texture | null;
  readonly maskNode: TextureNode | null;
  readonly uvSet: MapUvSet;
  readonly maskUvSet: MapUvSet;
  readonly gamma22: boolean;
  readonly tint: UniformNode<'vec3', Vector3> | null;
  readonly row0: UniformNode<'vec3', Vector3>;
  readonly row1: UniformNode<'vec3', Vector3>;
  readonly blend: UniformNode<'vec3', Vector3>; // blendFactor, blendToFull, strength
}

export interface SurfaceResponseBindings {
  readonly waterEffects: WaterEffectsBindings | null;
  readonly selfIllum: SelfIllumBindings | null;
  readonly foliageShading: FoliageShadingBindings;
  readonly foliageWind: FoliageWindUniforms | null;
  readonly environmentAo: EnvironmentAoBindings | null;
  readonly layerSurface: LayerSurfaceBindings | null;
  readonly layers: readonly SurfaceLayerBinding[];
  readonly details: readonly SurfaceDetailBinding[];
  readonly surfaceLayerCount: number;
  readonly hasNormal: boolean;
  readonly needsProjected: boolean;
  readonly needsSecondUv: boolean;
  readonly surfaceUvGrid: UniformNode<'vec4', Vector4> | null;
  readonly textureNodes: ReadonlyMap<Texture, TextureNode>;
}

/**
 * Binds surface normal/roughness, occlusion, microdetail, self-illumination,
 * foliage shading/wind, and water foam/caustics into typed TSL uniform/texture nodes.
 */
export function bindSurfaceMaps(
  material: MapMaterial,
  batch: MapBatch,
  loadTexture: (index: number, srgb: boolean) => Texture,
  whiteOcclusion: ReadonlySet<number>,
  options: {
    readonly windVolume?: (index: number) => Data3DTexture;
    readonly materialTime?: UniformNode<'float', number>;
    readonly windDirection?: UniformNode<'vec3', Vector3>;
    readonly windStrength?: UniformNode<'float', number>;
    readonly hasWaterDebris?: boolean;
    readonly hasWaterOpaqueScene?: boolean;
  } = {},
): SurfaceResponseBindings {
  const textureNodes = new Map<Texture, TextureNode>();
  const nodeFor = (tex: Texture): TextureNode => {
    let node = textureNodes.get(tex);
    if (node === undefined) {
      node = texture(tex);
      textureNodes.set(tex, node);
    }
    return node;
  };

  let waterEffects: WaterEffectsBindings | null = null;
  let selfIllum: SelfIllumBindings | null = null;
  let foliageShading: FoliageShadingBindings = {
    isFoliage: false,
    normalRoughness: null,
    normalRoughnessValues: null,
    vertexLighting: null,
    vertexLightingValues: null,
    transmissive: null,
  };
  let foliageWind: FoliageWindUniforms | null = null;
  let needsProjected = false;
  let needsSecondUv = false;

  const effects = material.response?.effects;
  if (effects !== undefined) {
    if (material.water !== null) {
      const water = effects.waterFoamCaustics;
      if (water != null) {
        let foam: WaterFoamUniforms | null = null;
        let debrisNormal: WaterDebrisNormalUniforms | null = null;
        let caustics: WaterCausticsUniforms | null = null;
        if (water.foamTexture !== null && water.foamDepth > 0 && water.foamRange.some((amount) => amount > 0)) {
          foam = {
            waterFoamMap: nodeFor(loadTexture(water.foamTexture, false)),
            waterFoamShape: uniform(new Vector3(water.foamScale, water.foamDepth, water.foamWobble)),
            waterFoamRange: uniform(new Vector2(water.foamRange[0], water.foamRange[1])),
            waterFoamColor: uniform(new Vector3(...water.foamColor)),
          };
        }
        if (water.debrisNormalTexture !== null && options.hasWaterDebris) {
          debrisNormal = {
            waterDebrisNormalMap: nodeFor(loadTexture(water.debrisNormalTexture, false)),
            waterDebrisNormalStrength: uniform(water.debrisNormalStrength),
          };
        }
        if (water.causticsEnabled && water.causticsStrength > 0 && options.hasWaterOpaqueScene) {
          caustics = {
            waterCausticShape: uniform(new Vector4(
              water.causticUvScale, water.causticDistortion, water.causticSharpness, water.causticDepthFalloff,
            )),
            waterCausticLight: uniform(new Vector2(water.causticsStrength, water.causticShadowCutoff)),
            waterCausticsTint: uniform(new Vector3(...water.causticsTint)),
            waterTriplanarCaustics: uniform(material.water.shader.kind === WATER_SHADER_KIND.fancy ? material.water.shader.triplanarCaustics : false),
          };
        }
        waterEffects = { foam, debrisNormal, caustics };
      }
    } else if (material.alpha !== 'multiply' && material.alpha !== 'mod2x') {
      const emission = effects.selfIllum;
      if (emission?.maskTexture != null) {
        const useSecondaryUv = emission.useSecondaryUv && batch.uvs2 !== null;
        if (useSecondaryUv) needsSecondUv = true;
        const maskTex = loadTexture(emission.maskTexture, true);
        selfIllum = {
          useSecondaryUv,
          maskRedOnly: maskTex.format === RedFormat,
          maskTexture: maskTex,
          mask: nodeFor(maskTex),
          tint: uniform(new Vector3(...emission.tint)),
          levels: uniform(new Vector3(emission.albedoFactor, emission.scale, emission.brightness)),
          scroll: uniform(new Vector2(emission.scrollSpeed[0], emission.scrollSpeed[1])),
        };
      }

      foliageShading = bindFoliageShading(material, batch, loadTexture);
      const foliage = effects.foliage;
      if (
        foliage != null
        && foliage.wind !== null
        && foliage.noiseMap !== null
        && batch.colors !== null
        && options.windVolume !== undefined
      ) {
        const volume = texture3D(options.windVolume(foliage.noiseMap));
        const shared = {
          foliageWindNoise: volume,
          mapMaterialTime: options.materialTime ?? uniform(0),
          foliageWindDirection: options.windDirection ?? uniform(new Vector3(...SURFACE_SHADING_CONFIG.defaultFoliageWindDirection)),
          foliageWindStrength: options.windStrength ?? uniform(SURFACE_SHADING_CONFIG.defaultFoliageWindStrength),
        };
        if (foliage.wind.mode === FOLIAGE_WIND_MODE.sway) {
          foliageWind = {
            ...shared,
            mode: FOLIAGE_WIND_MODE.sway,
            foliageSway: uniform(new Vector4(...foliage.wind.sway)),
            foliageFlutter: uniform(new Vector4(...foliage.wind.flutter)),
          };
        } else {
          const [first, second] = foliage.wind.layers;
          foliageWind = {
            ...shared,
            mode: FOLIAGE_WIND_MODE.noise,
            useEnvWind: foliage.wind.useEnvWind,
            foliageNoiseScale0: uniform(new Vector3(...first.scale)),
            foliageNoiseScale1: uniform(new Vector3(...second.scale)),
            foliageNoiseSpeed0: uniform(new Vector3(...first.speed)),
            foliageNoiseSpeed1: uniform(new Vector3(...second.speed)),
            foliageNoiseShape: uniform(new Vector4(first.strength, first.falloff, second.strength, second.falloff)),
          };
        }
      }
    }
  }

  if (
    (batch.light === null && batch.lightmapUvs === null)
    || material.water !== null
    || material.alpha === 'multiply'
    || material.alpha === 'mod2x'
  ) {
    return {
      waterEffects,
      selfIllum,
      foliageShading,
      foliageWind,
      environmentAo: null,
      layerSurface: null,
      layers: [],
      details: [],
      surfaceLayerCount: 0,
      hasNormal: false,
      needsProjected,
      needsSecondUv,
      surfaceUvGrid: null,
      textureNodes,
    };
  }

  let environmentAo: EnvironmentAoBindings | null = null;
  let layerSurface: LayerSurfaceBindings | null = null;
  if (material.blend?.kind === 'height' && material.blend.layers.some(({ occlusion }) => occlusion !== undefined)) {
    const layers = material.blend.layers;
    const lv = (i: number) => layers[i]?.occlusion?.levels ?? SURFACE_SHADING_CONFIG.defaultAoLevels;
    const bl = (i: number) => [
      layers[i]?.occlusion?.combine ?? SURFACE_SHADING_CONFIG.defaultAoBlend[0],
      layers[i]?.occlusion?.replace ?? SURFACE_SHADING_CONFIG.defaultAoBlend[1],
    ] as const;
    environmentAo = {
      levels: [
        uniform(new Vector3(...lv(0))),
        uniform(new Vector3(...lv(1))),
        uniform(new Vector3(...lv(2))),
      ],
      blend: [
        uniform(new Vector2(...bl(1))),
        uniform(new Vector2(...bl(2))),
      ],
    };
    const hasLayerNormal = material.surfaceLayers.some(({ normalRoughness }) => normalRoughness !== null)
      || (material.response?.detail.some(({ normal }) => normal !== null) ?? false);
    if (hasLayerNormal && layers.some(({ surface }) => surface !== undefined)) {
      const upperLayers = [layers[1]?.surface, layers[2]?.surface];
      const c0 = upperLayers[0]?.composition ?? SURFACE_SHADING_CONFIG.defaultLayerComposition;
      const c1 = upperLayers[1]?.composition ?? SURFACE_SHADING_CONFIG.defaultLayerComposition;
      let bevel: LayerBevelBindings | null = null;
      if (upperLayers.some((surface) => surface?.bevel !== undefined)) {
        const b0 = upperLayers[0]?.bevel;
        const b1 = upperLayers[1]?.bevel;
        const s0 = b0 === undefined ? SURFACE_SHADING_CONFIG.defaultBevelShape : [b0.spread, b0.softness, b0.offset, b0.strength] as const;
        const s1 = b1 === undefined ? SURFACE_SHADING_CONFIG.defaultBevelShape : [b1.spread, b1.softness, b1.offset, b1.strength] as const;
        const k0 = b0 === undefined ? SURFACE_SHADING_CONFIG.defaultBevelCurve : [b0.curve, b0.layerAmount[0], b0.layerAmount[1]] as const;
        const k1 = b1 === undefined ? SURFACE_SHADING_CONFIG.defaultBevelCurve : [b1.curve, b1.layerAmount[0], b1.layerAmount[1]] as const;
        bevel = {
          shape: [uniform(new Vector4(...s0)), uniform(new Vector4(...s1))],
          curveAndAmount: [uniform(new Vector3(...k0)), uniform(new Vector3(...k1))],
          shapeValues: [...s0, ...s1],
          curveValues: [...k0, ...k1],
        };
      }
      layerSurface = {
        composition: [uniform(new Vector4(...c0)), uniform(new Vector4(...c1))],
        compositionValues: [...c0, ...c1],
        bevel,
      };
    }
  }

  let surfaceLayerCount = 0;
  let hasNormal = false;
  const normalTexturesByIndex = new Map<number, { tex: Texture; node: TextureNode }>();
  const layers: SurfaceLayerBinding[] = [];

  for (const [index, layer] of material.surfaceLayers.entries()) {
    const sampleAo = layer.occlusion !== null && !(layer.occlusionChannel === 'r' && whiteOcclusion.has(layer.occlusion));
    if (layer.normalRoughness === null && !sampleAo) continue;
    surfaceLayerCount = material.surfaceLayers.length;

    let normalTexture: Texture | null = null;
    let normalNode: TextureNode | null = null;
    let normalRow0: UniformNode<'vec3', Vector3> | null = null;
    let normalRow1: UniformNode<'vec3', Vector3> | null = null;
    let normalUvValues: readonly number[] | null = null;
    if (layer.normalRoughness !== null) {
      hasNormal = true;
      let shared = normalTexturesByIndex.get(layer.normalRoughness);
      if (shared === undefined) {
        const tex = loadTexture(layer.normalRoughness, false);
        shared = { tex, node: nodeFor(tex) };
        normalTexturesByIndex.set(layer.normalRoughness, shared);
      }
      normalTexture = shared.tex;
      normalNode = shared.node;
      normalUvValues = layer.normalUv;
      normalRow0 = uniform(new Vector3(layer.normalUv[0], layer.normalUv[1], layer.normalUv[2]));
      normalRow1 = uniform(new Vector3(layer.normalUv[3], layer.normalUv[4], layer.normalUv[5]));
    }

    let occlusionTexture: Texture | null = null;
    let occlusionNode: TextureNode | null = null;
    let occlusionSource: SurfaceOcclusionSource = SURFACE_OCCLUSION_SOURCE.own;
    let occlusionCached = false;
    let aoRow0: UniformNode<'vec3', Vector3> | null = null;
    let aoRow1: UniformNode<'vec3', Vector3> | null = null;

    if (sampleAo && layer.occlusion !== null) {
      const blend = material.blend;
      const heightLayer = blend?.kind === 'height' ? blend.layers[index] : undefined;
      const colorIndex = heightLayer?.texture ?? (index === 0 ? material.texture : blend?.kind === 'mask' ? blend.layer2 : undefined);
      let hasTexel = false;
      if (layer.occlusion === heightLayer?.height) {
        occlusionSource = SURFACE_OCCLUSION_SOURCE.height;
        hasTexel = true;
      } else if (layer.occlusion === colorIndex && layer.occlusionChannel === SURFACE_CHANNEL.a) {
        occlusionSource = SURFACE_OCCLUSION_SOURCE.color;
        hasTexel = true;
      } else {
        occlusionSource = SURFACE_OCCLUSION_SOURCE.own;
        occlusionTexture = loadTexture(layer.occlusion, false);
        occlusionNode = nodeFor(occlusionTexture);
      }
      const albedoUv = heightLayer?.uv ?? (blend?.kind === 'mask'
        ? (index === 0 ? blend.layer1Uv : blend.layer2Uv)
        : [material.uvScale[0], 0, material.uvOffset[0], 0, material.uvScale[1], material.uvOffset[1]]);
      occlusionCached = hasTexel
        && layer.occlusionUvSet === (heightLayer?.uvSet ?? SURFACE_UV_SET.primary)
        && albedoUv.every((v, component) => v === layer.occlusionUv[component]);
      if (!occlusionCached) {
        aoRow0 = uniform(new Vector3(layer.occlusionUv[0], layer.occlusionUv[1], layer.occlusionUv[2]));
        aoRow1 = uniform(new Vector3(layer.occlusionUv[3], layer.occlusionUv[4], layer.occlusionUv[5]));
      }
    }

    if ((layer.normalRoughness !== null && layer.normalUvSet === SURFACE_UV_SET.projected)
      || (sampleAo && layer.occlusionUvSet === SURFACE_UV_SET.projected)) {
      needsProjected = true;
    }
    if ((layer.normalRoughness !== null && layer.normalUvSet === SURFACE_UV_SET.secondary)
      || (sampleAo && layer.occlusionUvSet === SURFACE_UV_SET.secondary)) {
      needsSecondUv = true;
    }

    layers.push({
      index,
      normalTexture,
      normalNode,
      normalUvSet: layer.normalUvSet,
      normalRow0,
      normalRow1,
      normalUvValues,
      sampleAo,
      occlusionTexture,
      occlusionNode,
      occlusionSource,
      occlusionCached,
      occlusionChannel: layer.occlusionChannel,
      occlusionUvSet: layer.occlusionUvSet,
      aoRow0,
      aoRow1,
    });
  }

  const detailTexturesByIndex = new Map<number, { tex: Texture; node: TextureNode }>();
  const details: SurfaceDetailBinding[] = [];

  for (const detail of material.response?.detail ?? []) {
    const loadDetail = (textureIndex: number | null) => {
      if (textureIndex === null) return null;
      let shared = detailTexturesByIndex.get(textureIndex);
      if (shared === undefined) {
        const tex = loadTexture(textureIndex, false);
        shared = { tex, node: nodeFor(tex) };
        detailTexturesByIndex.set(textureIndex, shared);
      }
      return shared;
    };
    const colorEntry = loadDetail(detail.color);
    const normalEntry = loadDetail(detail.normal);
    const maskEntry = detail.mask !== null && !whiteOcclusion.has(detail.mask) ? loadDetail(detail.mask) : null;
    if (normalEntry !== null) hasNormal = true;
    surfaceLayerCount = Math.max(surfaceLayerCount, detail.layer + 1);
    const mode = DETAIL_MODE_ID[detail.mode];
    if (detail.uvSet === SURFACE_UV_SET.projected) needsProjected = true;
    if (detail.uvSet === SURFACE_UV_SET.secondary || detail.maskUvSet === SURFACE_UV_SET.secondary) needsSecondUv = true;
    details.push({
      layer: detail.layer,
      mode,
      colorTexture: colorEntry?.tex ?? null,
      colorNode: colorEntry?.node ?? null,
      normalTexture: normalEntry?.tex ?? null,
      normalNode: normalEntry?.node ?? null,
      maskTexture: maskEntry?.tex ?? null,
      maskNode: maskEntry?.node ?? null,
      uvSet: detail.uvSet,
      maskUvSet: detail.maskUvSet,
      gamma22: detail.gamma22,
      tint: mode === DETAIL_MODE_ID.lightmapped ? uniform(new Vector3(...detail.tint)) : null,
      row0: uniform(new Vector3(detail.uv[0], detail.uv[1], detail.uv[2])),
      row1: uniform(new Vector3(detail.uv[3], detail.uv[4], detail.uv[5])),
      blend: uniform(new Vector3(detail.blendFactor, detail.blendToFull, detail.strength)),
    });
  }

  const surfaceUvGrid = surfaceLayerCount > 0
    ? uniform(new Vector4(batch.uvStep[0], batch.uvStep[1], batch.uvOrigin[0], batch.uvOrigin[1]))
    : null;

  return {
    waterEffects,
    selfIllum,
    foliageShading,
    foliageWind,
    environmentAo,
    layerSurface,
    layers,
    details,
    surfaceLayerCount,
    hasNormal,
    needsProjected,
    needsSecondUv,
    surfaceUvGrid,
    textureNodes,
  };
}

/** Source v8.2 directional lightmap lobe; tilts grazing divisors up so a flat normal always returns 1. */
export function tslMapDirectionalLightmap(
  packedDirection: Node<'vec3'>,
  tangentNormal: Node<'vec3'>,
): Node<'float'> {
  const minZ = SURFACE_SHADING_CONFIG.directionalLightmapMinZ;
  const maxXY = Math.sqrt(1.0 - minZ * minZ);
  const rawXY = packedDirection.rg.mul(2.0).sub(1.0);
  const xy = rawXY.mul(float(maxXY).div(max(float(maxXY), length(rawXY))));
  const z = sqrt(max(float(1.0).sub(dot(xy, xy)), float(minZ * minZ)));
  return mix(max(dot(vec3(xy, z), tangentNormal), float(0.0)).div(z), float(1.0), packedDirection.b);
}

/** Source 2 isotropic GGX direct sun specular (`pi` carried by light normalization). */
export function tslMapSunSpecular(
  n: Node<'vec3'>,
  view: Node<'vec3'>,
  noL: Node<'float'>,
  roughness: Node<'float'>,
  f0: Node<'vec3'>,
  sunDirection: Node<'vec3'>,
): Node<'vec3'> {
  const cfg = SURFACE_SHADING_CONFIG;
  const halfRaw = sunDirection.add(view);
  const halfVector = halfRaw.mul(inverseSqrt(max(dot(halfRaw, halfRaw), float(1e-8))));
  const noH = clamp(dot(n, halfVector), 0.0, 1.0);
  const noV = clamp(dot(n, view), 0.0, 1.0);
  const voH = clamp(dot(view, halfVector), 0.0, 1.0);
  const alpha = max(roughness.mul(roughness), float(cfg.ggxMinAlpha));
  const projected = noH.mul(alpha);
  const denom = float(1.0).sub(noH.mul(noH)).add(projected.mul(projected));
  const distribution = min(alpha.div(max(denom, float(1e-6))), float(cfg.ggxDistributionCap));
  const smith = roughness.add(1.0).mul(roughness.add(1.0)).mul(cfg.smithRoughnessScale);
  const visibility = float(cfg.smithVisibilityFactor).div(
    max(mix(noL, float(1.0), smith).mul(mix(noV, float(1.0), smith)), float(cfg.smithMinDenom)),
  );
  const fresnel = mix(f0, vec3(1.0), pow(float(1.0).sub(voH), float(cfg.fresnelExponent)));
  return fresnel.mul(distribution.mul(distribution).mul(visibility));
}

/** Decodes a Source 2 octahedral detail/layer normal from RG channels (y-x convention). */
export function tslDecodeDetailNormal(encoded: Node<'vec2'>): Node<'vec3'> {
  const hemi = vec2(encoded.x.add(encoded.y).sub(SURFACE_SHADING_CONFIG.octahedralCenterBias), encoded.y.sub(encoded.x));
  return normalize(vec3(hemi, float(1.0).sub(abs(hemi.x)).sub(abs(hemi.y))));
}

/** Screen-space derivative world-space normal mapping matching `surfaceLighting.ts`. */
export function tslMappedSurfaceNormal(
  encoded: Node<'vec2'>,
  uvNode: Node<'vec2'>,
  n: Node<'vec3'>,
  dx: Node<'vec3'>,
  dy: Node<'vec3'>,
  options: {
    readonly foliageNormalScale?: Node<'float'>;
    readonly keepBackfaceNormal?: boolean;
  } = {},
): Node<'vec3'> {
  const rawHemi = vec2(encoded.x.add(encoded.y).sub(SURFACE_SHADING_CONFIG.octahedralCenterBias), encoded.y.sub(encoded.x));
  const hemi = options.foliageNormalScale !== undefined ? rawHemi.mul(options.foliageNormalScale) : rawHemi;
  const mapN = vec3(hemi, float(1.0).sub(abs(rawHemi.x)).sub(abs(rawHemi.y)));
  const du = dFdx(uvNode);
  const dv = dFdy(uvNode);
  const det = du.x.mul(dv.y).sub(du.y.mul(dv.x));
  const rawTangent = dx.mul(dv.y).sub(dy.mul(du.y));
  const len2 = dot(rawTangent, rawTangent);
  const valid = det.notEqual(0.0).and(len2.greaterThan(0.0));
  const detSign = select(det.lessThan(0.0), float(-1.0), float(1.0));
  const tangent = rawTangent.mul(detSign.mul(inverseSqrt(max(len2, float(1e-12)))));
  const handedness = options.keepBackfaceNormal
    ? detSign.mul(faceDirection)
    : detSign;
  const bitangent = cross(n, tangent).mul(handedness);
  const perturbed = normalize(tangent.mul(mapN.x).add(bitangent.mul(mapN.y)).add(n.mul(mapN.z)));
  return select(valid, perturbed, n);
}

/** Applies an affine UV row pair plus optional scrolling surface motion. */
export function tslSurfaceCoord(
  uvNode: Node<'vec2'>,
  row0: Node<'vec3'>,
  row1: Node<'vec3'>,
  surfaceMotion: Node<'vec4'> | null,
): Node<'vec2'> {
  const p = vec3(uvNode, 1.0);
  const base = vec2(dot(row0, p), dot(row1, p));
  return surfaceMotion === null ? base : base.mul(surfaceMotion.xy).add(surfaceMotion.zw);
}

/**
 * Steep Parallax Occlusion Mapping (POM) with binary refinement & distance fade
 * controlled by the shared `mapPomStrength` uniform (`0` = immediate early return,
 * `0.65` = medium, `1.0` = high).
 *
 * Precomputes UV derivatives before marching and samples height with explicit
 * gradients so WGSL derivative uniformity is strictly respected.
 */
export interface HeightmapPomParams {
  readonly uvNode: Node<'vec2'>;
  readonly worldPosNode: Node<'vec3'>;
  readonly normalWorldNode: Node<'vec3'>;
  readonly viewDirWorldNode: Node<'vec3'>;
  readonly pomStrengthNode: Node<'float'>;
  readonly sampleHeightGrad: (uv: Node<'vec2'>, duvDx: Node<'vec2'>, duvDy: Node<'vec2'>) => Node<'float'>;
  readonly heightScaleNode?: Node<'float'>;
  readonly maxDepthScale?: number;
  readonly fadeStart?: number;
  readonly fadeEnd?: number;
}

export function tslHeightmapPom(params: HeightmapPomParams): Node<'vec2'> {
  const {
    uvNode, worldPosNode, normalWorldNode, viewDirWorldNode, pomStrengthNode,
    sampleHeightGrad, heightScaleNode,
    maxDepthScale = POM_CONFIG.defaultMaxDepthScale,
    fadeStart = POM_CONFIG.defaultFadeStart,
    fadeEnd = POM_CONFIG.defaultFadeEnd,
  } = params;

  const resultUv = uvNode.toVar();
  // Precompute gradients outside control flow for strict WGSL derivative uniformity.
  const duvDx = dFdx(uvNode);
  const duvDy = dFdy(uvNode);
  const tbn = tslTangentFrame(uvNode, normalWorldNode, worldPosNode);

  If(pomStrengthNode.greaterThan(POM_CONFIG.minEffectiveStrength), () => {
    const eyeDistance = length(cameraPosition.sub(worldPosNode));
    const distFade = float(1.0).sub(smoothstep(float(fadeStart), float(fadeEnd), eyeDistance));
    const effective = pomStrengthNode.mul(distFade);
    If(effective.greaterThan(POM_CONFIG.minEffectiveStrength), () => {
      const viewTS = transpose(tbn).mul(viewDirWorldNode);
      const noV = max(abs(viewTS.z), float(POM_CONFIG.minNoV));
      const scale = float(maxDepthScale).mul(effective).mul(heightScaleNode ?? float(1.0));
      const maxOffset = viewTS.xy.div(noV).mul(scale);

      const qualityFactor = mix(float(POM_CONFIG.minQualityFactor), float(1.0), clamp(pomStrengthNode, 0.0, 1.0));
      const numStepsFloat = max(
        float(POM_CONFIG.minLayers),
        mix(float(POM_CONFIG.steepLayers), float(POM_CONFIG.shallowLayers), clamp(noV, 0.0, 1.0)).mul(qualityFactor),
      );
      const numSteps = numStepsFloat.toInt();
      const deltaLayer = float(1.0).div(numStepsFloat);
      const deltaUv = maxOffset.div(numStepsFloat);

      const currentUv = uvNode.toVar();
      const currentLayer = float(0.0).toVar();
      const prevUv = uvNode.toVar();
      const prevLayer = float(0.0).toVar();
      const prevHeight = float(1.0).sub(sampleHeightGrad(currentUv, duvDx, duvDy)).toVar();
      const currHeight = prevHeight.toVar();

      Loop({ start: int(0), end: int(POM_CONFIG.maxLinearSteps), type: 'int', condition: '<' }, ({ i }) => {
        If(i.greaterThanEqual(numSteps).or(currentLayer.greaterThanEqual(currHeight)), () => {
          Break();
        });
        prevUv.assign(currentUv);
        prevLayer.assign(currentLayer);
        prevHeight.assign(currHeight);
        currentUv.subAssign(deltaUv);
        currentLayer.addAssign(deltaLayer);
        currHeight.assign(float(1.0).sub(sampleHeightGrad(currentUv, duvDx, duvDy)));
      });

      // Binary refinement (4 steps) between [prevUv, currentUv] for silhouette precision.
      const loUv = prevUv.toVar();
      const hiUv = currentUv.toVar();
      const loLayer = prevLayer.toVar();
      const hiLayer = currentLayer.toVar();
      Loop({ start: int(0), end: int(POM_CONFIG.binaryRefinementSteps), type: 'int', condition: '<' }, () => {
        const midUv = loUv.add(hiUv).mul(0.5);
        const midLayer = loLayer.add(hiLayer).mul(0.5);
        const midDepth = float(1.0).sub(sampleHeightGrad(midUv, duvDx, duvDy));
        If(midLayer.lessThan(midDepth), () => {
          loUv.assign(midUv);
          loLayer.assign(midLayer);
        }).Else(() => {
          hiUv.assign(midUv);
          hiLayer.assign(midLayer);
        });
      });

      resultUv.assign(loUv.add(hiUv).mul(0.5));
    });
  });

  return resultUv;
}

function tslProjectedDetail(
  sheet: TextureNode,
  n: Node<'vec3'>,
  sourcePosition: Node<'vec3'>,
  scale: Node<'vec2'>,
): Node<'vec3'> {
  const cfg = SURFACE_SHADING_CONFIG;
  const face = abs(vec3(n.x, n.z.negate(), n.y));
  const major = select(
    face.x.greaterThanEqual(face.y).and(face.x.greaterThanEqual(face.z)),
    int(0),
    select(face.y.greaterThanEqual(face.z), int(1), int(2)),
  );
  const median = select(
    major.equal(int(0)),
    select(face.y.greaterThanEqual(face.z), int(1), int(2)),
    select(
      major.equal(int(1)),
      select(face.z.greaterThanEqual(face.x), int(2), int(0)),
      select(face.x.greaterThanEqual(face.y), int(0), int(1)),
    ),
  );
  const first = select(major.equal(int(0)), face.x, select(major.equal(int(1)), face.y, face.z));
  const second = select(median.equal(int(0)), face.x, select(median.equal(int(1)), face.y, face.z));
  const rawWeights = clamp(vec2(first, second).sub(cfg.projectedWeightBias).mul(cfg.projectedWeightGain), 0.0, 1.0);
  const weightSum = rawWeights.x.add(rawWeights.y);
  const weights = select(weightSum.greaterThan(1e-5), rawWeights.div(max(weightSum, float(1e-5))), vec2(1.0, 0.0));

  const p = sourcePosition.mul(vec3(-1.0, 1.0, -1.0)).div(cfg.projectedWorldScale);
  const px = dFdx(p);
  const py = dFdy(p);

  const samplePlane = (axis: Node<'int'>): Node<'vec3'> => {
    const uvPlane = select(axis.equal(int(0)), p.yz, select(axis.equal(int(1)), p.xz, p.xy));
    const dxPlane = select(axis.equal(int(0)), px.yz, select(axis.equal(int(1)), px.xz, px.xy));
    const dyPlane = select(axis.equal(int(0)), py.yz, select(axis.equal(int(1)), py.xz, py.xy));
    const detail = tslDecodeDetailNormal(sheet.sample(uvPlane.mul(scale)).grad(dxPlane.mul(scale), dyPlane.mul(scale)).rg);
    const uVec = select(axis.equal(int(0)), vec3(0.0, 1.0, 0.0), vec3(-1.0, 0.0, 0.0));
    const vVec = select(axis.equal(int(2)), vec3(0.0, -1.0, 0.0), vec3(0.0, 0.0, 1.0));
    return uVec.mul(detail.x).sub(vVec.mul(detail.y));
  };

  const offset = samplePlane(major).mul(weights.x).toVar();
  If(weights.y.greaterThan(0.0), () => {
    offset.addAssign(samplePlane(median).mul(weights.y));
  });
  return normalize(n.add(vec3(offset.x, offset.z, offset.y.negate())));
}

function tslDetailOverlay(albedo: Node<'vec3'>, detail: Node<'vec3'>, gamma22: boolean): Node<'vec3'> {
  const cfg = SURFACE_SHADING_CONFIG;
  const safeAlbedo = max(albedo, vec3(0.0));
  const encoded = gamma22 ? pow(safeAlbedo, vec3(1.0 / cfg.gamma22)) : tslLinearToSrgb(safeAlbedo);
  const color = detail.mul(cfg.detailOverlayScale);
  const low = color.mul(encoded).mul(2.0);
  const high = vec3(1.0).sub(vec3(1.0).sub(color).mul(vec3(1.0).sub(encoded)).mul(2.0));
  const overlay = mix(low, high, encoded.greaterThanEqual(0.5).toVec3());
  if (gamma22) return pow(max(overlay, vec3(0.0)), vec3(cfg.gamma22));
  const clamped = max(overlay, vec3(0.0));
  const linHigh = pow(clamped.add(cfg.srgbOffset).div(cfg.srgbScale), vec3(cfg.srgbExponent));
  const linLow = clamped.div(cfg.srgbSlope);
  return mix(linHigh, linLow, clamped.lessThanEqual(cfg.srgbThreshold).toVec3());
}

/** Dual-layer window interior parallax (`MAP_PARALLAX`). */
export interface MapParallaxUniforms {
  readonly mapParallaxMaskTexture: TextureNode;
  readonly mapParallaxLayer1: TextureNode;
  readonly mapParallaxLayer2: TextureNode;
  readonly mapParallaxShape0: UniformNode<'vec4', Vector4>;
  readonly mapParallaxShape1: UniformNode<'vec4', Vector4>;
  readonly mapParallaxTint0: UniformNode<'vec3', Vector3>;
  readonly mapParallaxTint1: UniformNode<'vec3', Vector3>;
  readonly mapParallaxFresnel: UniformNode<'float', number>;
}

export interface MapParallaxResult {
  readonly color: Node<'vec3'>;
  readonly emission: Node<'vec3'>;
  readonly mask: Node<'float'>;
}

export function tslMapParallax(
  outside: Node<'vec3'>,
  mapUv: Node<'vec2'>,
  surfaceUvXY: Node<'vec2'>,
  normal: Node<'vec3'>,
  worldPos: Node<'vec3'>,
  viewDir: Node<'vec3'>,
  parallax: MapParallaxUniforms,
  layer0Normal?: {
    readonly normalNode: TextureNode;
    readonly row0: Node<'vec3'>;
    readonly row1: Node<'vec3'>;
    readonly surfaceMotion: Node<'vec4'> | null;
  } | null,
): MapParallaxResult {
  const frame = tslTangentFrame(mapUv, normal, worldPos);
  const noV = clamp(dot(viewDir, normal), SURFACE_SHADING_CONFIG.parallaxMinNoV, 1.0);
  const viewTangent = transpose(frame).mul(viewDir);
  const shift = viewTangent.xy.mul(pow(noV, float(SURFACE_SHADING_CONFIG.parallaxShiftExponent)));

  let refraction: Node<'vec2'> = vec2(0.0);
  let rough: Node<'float'> = float(0.0);
  if (layer0Normal != null) {
    const texel = layer0Normal.normalNode.sample(
      tslSurfaceCoord(surfaceUvXY, layer0Normal.row0, layer0Normal.row1, layer0Normal.surfaceMotion),
    ).rgb;
    const hemi = vec2(texel.x.add(texel.y).sub(SURFACE_SHADING_CONFIG.octahedralCenterBias), texel.x.sub(texel.y));
    refraction = normalize(vec3(hemi, float(1.0).sub(abs(hemi.x)).sub(abs(hemi.y)))).xy;
    rough = texel.b;
  }

  const shape1 = parallax.mapParallaxShape0;
  const shape2 = parallax.mapParallaxShape1;
  const a = parallax.mapParallaxLayer1
    .sample(mapUv.add(shift.mul(shape1.x)).add(refraction.mul(shape1.y)))
    .bias(mix(shape1.z, shape1.w, rough));
  const b = parallax.mapParallaxLayer2
    .sample(mapUv.add(shift.mul(shape2.x)).add(refraction.mul(shape2.y)))
    .bias(mix(shape2.z, shape2.w, rough)).rgb;
  const mask = parallax.mapParallaxMaskTexture.sample(mapUv).r;
  const emission = mix(
    b.mul(parallax.mapParallaxTint1).mul(pow(noV, parallax.mapParallaxFresnel)),
    a.rgb.mul(parallax.mapParallaxTint0),
    a.a,
  ).mul(float(1.0).sub(mask));
  const color = mix(mix(b, a.rgb, a.a), outside, mask);
  return { color, emission, mask };
}

/** Evaluates self-illumination mask with optional scroll and albedo modulation. */
export function tslSelfIllumination(
  selfIllum: SelfIllumBindings,
  baseColor: Node<'vec3'>,
  uvNode: Node<'vec2'>,
  materialTime: Node<'float'>,
): Node<'vec3'> {
  const sample = selfIllum.mask.sample(uvNode.add(selfIllum.scroll.mul(materialTime).fract()));
  const mask = selfIllum.maskRedOnly ? vec3(sample.r) : sample.rgb;
  return mask
    .mul(selfIllum.tint)
    .mul(mix(vec3(1.0), baseColor, selfIllum.levels.x))
    .mul(selfIllum.levels.y)
    .mul(exp2(selfIllum.levels.z));
}

export interface ShadeMappedSurfaceParams {
  readonly surface: SurfaceResponseBindings;
  readonly albedo: Node<'vec3'>;
  readonly normal: Node<'vec3'>;
  readonly metalness: Node<'float'>;
  readonly worldPos: Node<'vec3'>;
  readonly viewDir: Node<'vec3'>;
  readonly sourcePosition: Node<'vec3'> | null;
  readonly mapUv: Node<'vec2'>;
  readonly surfaceUv: Node<'vec4'>;
  readonly tint: Node<'vec4'>;
  readonly paint: Node<'vec4'> | null;
  readonly surfaceWeights: Node<'vec3'>;
  readonly surfacePackedAo: Node<'vec3'>;
  readonly environmentAoWeights: Node<'vec2'>;
  readonly mapReflectance: Node<'float'>;
  readonly surfaceMotion: Node<'vec4'> | null;
  readonly materialTime: Node<'float'>;
  readonly pomStrength: Node<'float'>;
  readonly wetness: WetnessBindings | null;
  readonly wetNewBlending: boolean;
  readonly wetHeightInit: Node<'float'>;
  readonly wetDarkeningInit: Node<'float'>;
  readonly sampleWetWaves: ((uv: Node<'vec2'>) => Node<'vec4'>) | null;
  readonly borderRoughness: BorderRoughnessBindings | null;
  readonly borderAmount2: Node<'vec2'>;
  readonly borderAmount3: Node<'vec2'>;
  readonly layerSurfaceCombine: ((
    index: number,
    faceNormal: Node<'vec3'>,
    upperNormal: Node<'vec3'>,
    upperRoughness: Node<'float'>,
    lowerNormal: Node<'vec3'>,
    lowerRoughness: Node<'float'>,
  ) => { readonly normal: Node<'vec3'>; readonly roughness: Node<'float'> }) | null;
  readonly sampleLayerOcclusion: (layerIndex: number, uv: Node<'vec2'>) => Node<'vec4'>;
  readonly directionalMap: TextureNode | null;
  readonly lightmapUv: Node<'vec2'> | null;
  readonly mapLightingFn: (directional: Node<'float'>) => Node<'vec4'>;
  readonly pixelProbeLightFn: ((baked: Node<'vec4'>, normal: Node<'vec3'>) => Node<'vec4'>) | null;
  readonly pixelProbes: DirectionalActorProbeUniforms | null;
  readonly sunDirection: Node<'vec3'>;
  readonly sunColor: Node<'vec3'>;
  readonly sunVisibilityFn: (baked: Node<'float'>, noL: Node<'float'>, normal: Node<'vec3'>) => Node<'float'>;
  readonly pointLightingFn: (normal: Node<'vec3'>) => Node<'vec3'>;
  readonly foliageHeightAlpha: Node<'vec2'> | null;
  readonly keepBackfaceNormal: boolean;
  readonly specularAA: boolean;
  readonly isGlass: boolean;
  readonly glassRoughness: Node<'float'> | null;
  readonly localReflection: {
    readonly sampleLocalReflection: (worldPos: Node<'vec3'>, ray: Node<'vec3'>, roughness: Node<'float'>) => Node<'vec3'>;
    readonly sampleSurfaceReflection: (
      pos: Node<'vec3'>,
      ray: Node<'vec3'>,
      normal: Node<'vec3'>,
      roughness: Node<'float'>,
      metalness: Node<'float'>,
      irradiance: Node<'vec3'>,
    ) => Node<'vec3'>;
    readonly environmentBrdf: ((f0: Node<'vec3'>, noV: Node<'float'>, roughness: Node<'float'>) => { readonly single: Node<'vec3'>; readonly multi: Node<'vec3'> }) | null;
    readonly environmentFresnel: (f0: Node<'vec3'>, noV: Node<'float'>, roughness: Node<'float'>) => Node<'vec3'>;
    readonly specularDirection: (normal: Node<'vec3'>, view: Node<'vec3'>, roughness: Node<'float'>) => Node<'vec3'>;
  } | null;
  readonly localLights: BakedLocalLightUniforms | null;
  readonly shadowMapSample: Node<'vec4'> | null;
  readonly localShadowVisibility?: LocalShadowVisibilityFn;
}

export interface ShadeMappedSurfaceResult {
  readonly color: Node<'vec3'>;
  readonly glassNormal: Node<'vec3'>;
  readonly glassPaneRoughness: Node<'float'>;
}

function remapEnvironmentAo(alpha: Node<'float'>, levels: Node<'vec3'>): Node<'float'> {
  const val = select(levels.y.equal(0.0), float(1.0), pow(max(alpha, float(0.0)), levels.y));
  return clamp(mix(levels.x, levels.z, val), 0.0, 1.0);
}

function combineEnvironmentAo(
  below: Node<'float'>,
  above: Node<'float'>,
  weight: Node<'float'>,
  composition: Node<'vec2'>,
): Node<'float'> {
  const combined = mix(below.mul(mix(float(1.0), above, weight.mul(composition.x))), above, weight.mul(composition.y));
  return select(weight.lessThanEqual(SURFACE_SHADING_CONFIG.blendWeightCutoff), below, combined);
}

/**
 * Full CS2 PBR surface response shader in TSL: multi-layer normal/roughness/AO,
 * microdetails, height-blend bevel & border roughness, wetness/puddles (with POM),
 * directional lightmaps, foliage specular/transmission, environment BRDF & local IBL,
 * and baked local lights.
 */
export function tslShadeMappedSurface(params: ShadeMappedSurfaceParams): ShadeMappedSurfaceResult {
  const {
    surface, normal, metalness, worldPos, viewDir, sourcePosition, mapUv, surfaceUv, tint,
    paint, surfaceWeights, surfacePackedAo, environmentAoWeights, mapReflectance, surfaceMotion,
    materialTime, pomStrength, wetness, wetNewBlending, wetHeightInit, wetDarkeningInit,
    sampleWetWaves, borderRoughness, borderAmount2, borderAmount3, layerSurfaceCombine,
    sampleLayerOcclusion, directionalMap, lightmapUv, mapLightingFn, pixelProbeLightFn,
    pixelProbes, sunDirection, sunColor, sunVisibilityFn, pointLightingFn, foliageHeightAlpha,
    keepBackfaceNormal, specularAA, isGlass, glassRoughness, localReflection, localLights,
    shadowMapSample, localShadowVisibility,
  } = params;

  const albedo = params.albedo.toVar();
  const occlusion = float(1.0).toVar();
  const mappedNormal = normal.toVar();
  const dx = dFdx(worldPos);
  const dy = dFdy(worldPos);
  const hasNormalOrWet = surface.hasNormal || wetness !== null;
  const roughness = float(1.0).toVar();
  const specularWeight = float(surface.hasNormal ? 0.0 : 1.0).toVar();

  let surfaceProjection: Node<'vec2'> | null = null;
  if (surface.needsProjected || wetness?.needsProjected) {
    const srcPos = sourcePosition ?? vec3(worldPos.x, worldPos.z.negate(), worldPos.y);
    const face = abs(vec3(normal.x, normal.z.negate(), normal.y));
    const p = srcPos.mul(vec3(-1.0, 1.0, -1.0)).div(SURFACE_SHADING_CONFIG.projectedWorldScale);
    surfaceProjection = select(
      face.x.greaterThan(face.y).and(face.x.greaterThan(face.z)),
      p.yz,
      select(face.y.greaterThan(face.z), p.xz, p.xy),
    );
  }

  const pickUvSet = (set: MapUvSet): Node<'vec2'> => {
    if (set === SURFACE_UV_SET.projected) return surfaceProjection ?? surfaceUv.xy;
    if (set === SURFACE_UV_SET.secondary) return surfaceUv.zw;
    return surfaceUv.xy;
  };

  const weightFor = (index: number): Node<'float'> =>
    index === 0 ? surfaceWeights.x : index === 1 ? surfaceWeights.y : surfaceWeights.z;
  const packedAoFor = (index: number): Node<'float'> =>
    index === 0 ? surfacePackedAo.x : index === 1 ? surfacePackedAo.y : surfacePackedAo.z;

  const borderLayerRoughness = vec3(1.0).toVar();
  const layerRoughnessArr: Node<'float'>[] = [float(1.0), float(1.0), float(1.0)];
  const layerNormals: Node<'vec3'>[] = [];
  const lightmappedDetails: { readonly index: number; readonly color: Node<'vec3'>; readonly strength: Node<'float'> }[] = [];

  const layerByIndex = new Map<number, SurfaceLayerBinding>();
  for (const layer of surface.layers) layerByIndex.set(layer.index, layer);
  const detailByLayer = new Map<number, SurfaceDetailBinding>();
  for (const detail of surface.details) detailByLayer.set(detail.layer, detail);

  const layerSurface = surface.layerSurface !== null;
  const environmentAo = surface.environmentAo !== null;

  for (let index = 0; index < surface.surfaceLayerCount; index += 1) {
    const layer = layerByIndex.get(index);
    const detail = detailByLayer.get(index);
    const weight = weightFor(index);
    const layerNormal = normal.toVar();

    if (layer?.normalNode != null && layer.normalRow0 !== null && layer.normalRow1 !== null) {
      const uvCoord = tslSurfaceCoord(pickUvSet(layer.normalUvSet), layer.normalRow0, layer.normalRow1, surfaceMotion);
      const nr = layer.normalNode.sample(uvCoord).rgb;
      if (layerSurface) {
        const encodedNormal = tslDecodeDetailNormal(nr.rg);
        const maxAxis = max(abs(encodedNormal.x), abs(encodedNormal.y)).div(SURFACE_SHADING_CONFIG.layerSlopeAxisDivisor);
        const slope = encodedNormal.xy.div(max(abs(encodedNormal.z), max(maxAxis, float(1e-6))));
        const frame = tslTangentFrame(uvCoord, normal, worldPos);
        layerNormal.assign(normalize(frame.mul(vec3(slope, 1.0))));
        layerRoughnessArr[index] = nr.b;
      } else {
        const foliageNormalScale = surface.foliageShading.normalRoughness?.x;
        layerNormal.assign(tslMappedSurfaceNormal(nr.rg, uvCoord, normal, dx, dy, {
          ...(foliageNormalScale === undefined ? {} : { foliageNormalScale }),
          keepBackfaceNormal,
        }));
      }
      roughness.addAssign(weight.mul(nr.b.sub(1.0)));
      if (index === 0) borderLayerRoughness.x.assign(nr.b);
      else if (index === 1) borderLayerRoughness.y.assign(nr.b);
      else if (index === 2) borderLayerRoughness.z.assign(nr.b);
      specularWeight.addAssign(weight);
    }

    if (detail !== undefined) {
      const maskUv = detail.maskUvSet === SURFACE_UV_SET.secondary ? surfaceUv.zw : mapUv;
      const detailAmount = detail.mode !== DETAIL_MODE_ID.environment && detail.mode !== DETAIL_MODE_ID.lightmapped
        ? detail.blend.x.mul(max(detail.maskNode !== null ? detail.maskNode.sample(maskUv).r : float(1.0), detail.blend.y))
        : float(1.0);
      const detailUv = detail.uvSet !== SURFACE_UV_SET.projected || detail.colorNode !== null
        ? tslSurfaceCoord(pickUvSet(detail.uvSet), detail.row0, detail.row1, surfaceMotion)
        : vec2(0.0);

      if (detail.colorNode !== null) {
        const colorSample = detail.colorNode.sample(detailUv).rgb;
        if (detail.mode === DETAIL_MODE_ID.lightmapped) {
          lightmappedDetails.push({
            index,
            color: colorSample.mul(detail.tint ?? vec3(1.0)),
            strength: detail.blend.x,
          });
        } else {
          const target = detail.mode === DETAIL_MODE_ID.mod2x
            ? albedo.mul(colorSample.mul(SURFACE_SHADING_CONFIG.detailMod2xScale))
            : tslDetailOverlay(albedo, colorSample, detail.gamma22);
          albedo.assign(mix(albedo, target, detailAmount.mul(weight)));
        }
      }

      if (detail.normalNode !== null) {
        if (detail.mode === DETAIL_MODE_ID.environment) {
          const detailDir = detail.uvSet === SURFACE_UV_SET.projected
            ? tslProjectedDetail(
              detail.normalNode,
              normal,
              sourcePosition ?? vec3(worldPos.x, worldPos.z.negate(), worldPos.y),
              vec2(detail.row0.x, detail.row1.y),
            )
            : tslMappedSurfaceNormal(detail.normalNode.sample(detailUv).rg, detailUv, normal, dx, dy, {
              ...(surface.foliageShading.normalRoughness === null ? {} : { foliageNormalScale: surface.foliageShading.normalRoughness.x }),
              keepBackfaceNormal,
            });
          const detailWorld = normalize(mix(normal, detailDir, detail.blend.z));
          layerNormal.assign(normalize(layerNormal.add(detailWorld).sub(normal)));
        } else {
          const frame = tslTangentFrame(surfaceUv.xy, normal, worldPos);
          const baseTS = transpose(frame).mul(layerNormal);
          const rawBump = tslDecodeDetailNormal(detail.normalNode.sample(detailUv).rg);
          const bump = mix(vec3(0.0, 0.0, 1.0), rawBump, detailAmount.mul(detail.blend.z));
          const combined = baseTS.add(vec3(bump.xy.mul(baseTS.z), 0.0));
          layerNormal.assign(normalize(frame.mul(combined)));
        }
      }
    }

    layerNormals.push(layerNormal);
    if (!layerSurface && (layer?.normalNode != null || detail?.normalNode != null)) {
      mappedNormal.addAssign(weight.mul(layerNormal.sub(normal)));
    }

    let occlusionSample: Node<'float'> | null = null;
    if (layer?.sampleAo) {
      if (layer.occlusionCached) {
        occlusionSample = packedAoFor(index);
      } else if (layer.aoRow0 !== null && layer.aoRow1 !== null) {
        const aoUv = tslSurfaceCoord(pickUvSet(layer.occlusionUvSet), layer.aoRow0, layer.aoRow1, surfaceMotion);
        const sampled = layer.occlusionNode !== null
          ? layer.occlusionNode.sample(aoUv)
          : sampleLayerOcclusion(index, aoUv);
        occlusionSample = selectVec4Channel(sampled, layer.occlusionChannel);
      }
    }

    if (environmentAo && surface.environmentAo !== null) {
      const aoLayer = remapEnvironmentAo(occlusionSample ?? float(1.0), surface.environmentAo.levels[index]!);
      if (index === 0) {
        occlusion.assign(aoLayer);
      } else {
        const aoW = index === 1 ? environmentAoWeights.x : environmentAoWeights.y;
        occlusion.assign(combineEnvironmentAo(occlusion, aoLayer, aoW, surface.environmentAo.blend[index - 1]!));
      }
    } else if (occlusionSample !== null) {
      occlusion.addAssign(weight.mul(occlusionSample.sub(1.0)));
    }
  }

  if (layerSurface && layerSurfaceCombine !== null && layerNormals.length > 0) {
    mappedNormal.assign(layerNormals[0]!);
    roughness.assign(layerRoughnessArr[0]!);
    for (let index = 1; index < layerNormals.length; index += 1) {
      const combined = layerSurfaceCombine(
        index - 1,
        normal,
        layerNormals[index]!,
        layerRoughnessArr[index]!,
        mappedNormal,
        roughness,
      );
      mappedNormal.assign(combined.normal);
      roughness.assign(combined.roughness);
    }
  }

  if (lightmappedDetails.length > 0) {
    const first = lightmappedDetails[0]!;
    const second = lightmappedDetails[1];
    const detailColor = second === undefined
      ? first.color
      : mix(first.color, second.color, surfaceWeights.y);
    const detailStrength = second === undefined
      ? first.strength
      : mix(first.strength, second.strength, surfaceWeights.y);
    albedo.mulAssign(mix(vec3(1.0), detailColor.mul(2.0), detailStrength));
  }

  mappedNormal.assign(select(dot(mappedNormal, mappedNormal).greaterThan(1e-8), normalize(mappedNormal), normal));
  const reflectance = mapReflectance.toVar();
  const ambientNormal = mappedNormal.toVar();

  if (borderRoughness !== null && !layerSurface && surface.hasNormal) {
    roughness.assign(tslBorderRoughness(
      borderLayerRoughness,
      surfaceWeights,
      borderRoughness.borderShape0,
      borderRoughness.borderShape1,
      borderAmount2,
      borderAmount3,
    ));
  }

  const puddleScattering = float(0.0).toVar();
  if (wetness !== null && sampleWetWaves !== null) {
    const wetHeight = wetHeightInit.toVar();
    if (wetness.height !== null) {
      const baseWetUv = tslSurfaceCoord(
        pickUvSet(wetness.height.uvSet),
        wetness.height.uvRow0,
        wetness.height.uvRow1,
        surfaceMotion,
      );
      const heightTexNode = wetness.height.textureNode;
      const pomWetUv = tslHeightmapPom({
        uvNode: baseWetUv,
        worldPosNode: worldPos,
        normalWorldNode: normal,
        viewDirWorldNode: viewDir,
        pomStrengthNode: pomStrength,
        sampleHeightGrad: (uvCoord, gDx, gDy) => heightTexNode.sample(uvCoord).grad(gDx, gDy).r,
        heightScaleNode: wetness.height.band.x,
      });
      const wetRawHeight = heightTexNode.sample(pomWetUv).r;
      wetHeight.assign(tslWetLayerHeight(wetRawHeight, wetness.height.band, wetness.wetHeightShape, wetNewBlending));
    }
    const wetResult = tslApplyMapWetness({
      wetness,
      newBlending: wetNewBlending,
      faceNormal: normal,
      sourcePosition: sourcePosition ?? vec3(worldPos.x, worldPos.z.negate(), worldPos.y),
      paint: paint ?? vec4(0.0, 0.0, 0.0, 1.0),
      wetHeight,
      wetDarkeningStrength: wetDarkeningInit,
      materialTime,
      albedo,
      normal: mappedNormal,
      roughness,
      ao: occlusion,
      reflectance,
      sampleWaves: sampleWetWaves,
    });
    albedo.assign(wetResult.albedo);
    mappedNormal.assign(wetResult.normal);
    ambientNormal.assign(wetResult.ambientNormal);
    puddleScattering.assign(wetResult.scattering);
    roughness.assign(wetResult.roughness);
    occlusion.assign(wetResult.ao);
    reflectance.assign(wetResult.reflectance);
    specularWeight.assign(max(specularWeight, wetResult.amount));
  }

  let directional: Node<'float'> = float(1.0);
  if (directionalMap !== null && lightmapUv !== null) {
    const dirFrame = tslTangentFrame(surfaceUv.xy, normal, worldPos);
    const dirNormal = wetness !== null ? ambientNormal : mappedNormal;
    const tangentNormal = transpose(dirFrame).mul(dirNormal);
    directional = tslMapDirectionalLightmap(directionalMap.sample(lightmapUv).rgb, tangentNormal);
  }

  const rawLight = mapLightingFn(directional);
  const light = pixelProbeLightFn !== null ? pixelProbeLightFn(rawLight, normal) : rawLight;
  const noL = max(dot(mappedNormal, sunDirection), float(0.0));
  const sunVisibility = sunVisibilityFn(light.a, noL, normal);

  const diffuse = albedo.mul(float(1.0).sub(metalness)).toVar();
  if (surface.foliageShading.isFoliage) {
    const foliageLighting = tslFoliageVertexResponse(foliageHeightAlpha, surface.foliageShading.vertexLighting);
    occlusion.mulAssign(foliageLighting.x);
    diffuse.mulAssign(foliageLighting.y);
  }

  const direct = diffuse.toVar();
  const roughnessForLocal = float(SURFACE_SHADING_CONFIG.defaultLocalRoughness).toVar();
  const indirect = diffuse.mul(light.rgb).mul(occlusion).toVar();
  const glassNormal = mappedNormal.toVar();
  const glassPaneRoughness = (glassRoughness ?? float(0.0)).toVar();

  if (hasNormalOrWet) {
    const foliageRoughness = surface.foliageShading.isFoliage && surface.foliageShading.normalRoughness !== null
      ? tslFoliageRoughness(vec2(roughness), normal, surface.foliageShading.normalRoughness)
      : null;

    if (foliageRoughness !== null) {
      roughness.assign(foliageRoughness.x);
    } else if (specularAA) {
      const nx = dFdx(mappedNormal);
      const ny = dFdy(mappedNormal);
      const variance = min(
        dot(nx, nx).add(dot(ny, ny)).mul(SURFACE_SHADING_CONFIG.specularAaVarianceScale),
        float(SURFACE_SHADING_CONFIG.specularAaMaxVariance),
      );
      roughness.assign(sqrt(min(float(1.0), roughness.mul(roughness).add(variance))));
    }
    roughness.assign(clamp(roughness, 0.0, 1.0));
    roughnessForLocal.assign(roughness);
    const f0 = mix(vec3(reflectance), albedo, metalness);

    if (surface.foliageShading.isFoliage) {
      direct.addAssign(tslFoliageSunSpecular(mappedNormal, viewDir, roughness, f0, sunDirection).mul(occlusion.mul(specularWeight)));
    } else {
      direct.addAssign(tslMapSunSpecular(mappedNormal, viewDir, noL, roughness, f0, sunDirection).mul(specularWeight));
    }

    if (isGlass) {
      glassNormal.assign(mappedNormal);
      glassPaneRoughness.assign(mix(glassRoughness ?? float(0.0), roughness, specularWeight));
    } else if (localReflection !== null) {
      If(specularWeight.greaterThan(SURFACE_SHADING_CONFIG.minSpecularWeight), () => {
        if (surface.foliageShading.isFoliage && foliageRoughness !== null) {
          const meanRoughness = dot(foliageRoughness, vec2(0.5));
          indirect.addAssign(
            tslFoliageReflection(
              mappedNormal,
              viewDir,
              worldPos,
              meanRoughness,
              f0,
              sunColor.mul(noL.mul(sunVisibility)),
              light.rgb,
              localReflection.sampleLocalReflection,
              localReflection.specularDirection,
            ).mul(occlusion.mul(specularWeight)),
          );
        } else {
          const noV = dot(mappedNormal, viewDir);
          const single = vec3(0.0).toVar();
          const multi = vec3(0.0).toVar();
          const ray = vec3(0.0).toVar();
          if (localReflection.environmentBrdf !== null) {
            const brdf = localReflection.environmentBrdf(f0, noV, roughness);
            single.assign(brdf.single.mul(specularWeight));
            multi.assign(brdf.multi.mul(specularWeight));
            ray.assign(localReflection.specularDirection(mappedNormal, viewDir, roughness));
          } else {
            single.assign(localReflection.environmentFresnel(f0, noV, roughness).mul(specularWeight));
            ray.assign(reflect(viewDir.negate(), mappedNormal));
          }
          const reflected = localReflection.sampleSurfaceReflection(worldPos, ray, mappedNormal, roughness, metalness, light.rgb);
          const specularIbl = wetness !== null
            ? single.add(multi).mul(reflected)
            : single.mul(reflected).add(multi.mul(light.rgb));
          indirect.assign(indirect.mul(max(vec3(1.0).sub(single).sub(multi), vec3(0.0))).add(specularIbl.mul(occlusion)));
        }
      });
    }
  }

  const result = indirect.add(direct.mul(sunColor).mul(noL.mul(sunVisibility))).add(diffuse.mul(pointLightingFn(mappedNormal))).toVar();
  if (wetness !== null) {
    result.addAssign(
      diffuse.mul(sunColor).mul(sunVisibility).mul(tslPuddleDiffuse(ambientNormal, mappedNormal, sunDirection, puddleScattering).sub(noL)),
    );
  }

  const localTransmitted = vec3(0.0).toVar();
  if (localLights !== null) {
    If(localLights.mapLocalLightCount.greaterThan(int(0)), () => {
      const f0 = mix(vec3(reflectance), albedo, metalness);
      const local = tslBakedLocalLightsDetailed(
        worldPos,
        mappedNormal,
        roughnessForLocal,
        f0,
        localLights,
        localShadowVisibility,
        {
          viewDirectionNode: viewDir,
          directShadowMaskNode: shadowMapSample ?? vec4(0.0),
          ...(wetness !== null ? {
            ambientNormalNode: ambientNormal,
            puddleScatteringNode: puddleScattering,
            puddleDiffuseFn: tslPuddleDiffuse,
          } : {}),
          ...(surface.foliageShading.transmissive !== null ? { transmissiveNormalNode: normal } : {}),
        },
      );
      result.addAssign(diffuse.mul(local.diffuse).add(local.specular));
      if (surface.foliageShading.transmissive !== null) {
        localTransmitted.assign(local.transmitted);
      }
    });
  }

  if (surface.foliageShading.transmissive !== null) {
    result.addAssign(tslFoliageTransmission({
      transmissive: surface.foliageShading.transmissive,
      albedo,
      mapUv,
      tint,
      normal,
      worldPos,
      bakedSun: light.a,
      localLight: localTransmitted,
      sunDirection,
      sunColor,
      sunVisibilityFn,
      pixelProbes,
    }));
  }

  return { color: result, glassNormal, glassPaneRoughness };
}
