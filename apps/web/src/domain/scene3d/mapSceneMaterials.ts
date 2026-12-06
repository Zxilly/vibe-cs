/** One WebGPU NodeMaterial per batch: builds its composable TSL graph and typed uniform nodes. */
import {
  AdditiveBlending, CustomBlending, type Data3DTexture, DoubleSide, DstColorFactor,
  FrontSide, OneFactor, SrcColorFactor, Vector2, Vector3, Vector4, ZeroFactor,
  type Plane, type Texture,
} from 'three';
import { texture, uniform, uniformArray } from 'three/tsl';
import {
  MeshBasicNodeMaterial, type TextureNode, type UniformNode,
} from 'three/webgpu';

import type { MapBatch, MapBlend, MapLayer, MapMaterial, MapScene, MapWater } from '../../data/mapSceneBinary';
import {
  foliageCoverageAvailable, mipCoverageUniforms,
  type FoliageCoverageRenderer, type MipCoverageUniforms,
} from './mapFoliageCoverage';
import { baseUvTransform, waveOctaves, waveOffsets, type Pair } from './mapSceneMath';
import {
  MAP_ALPHA_MODE, MAP_BLEND_KIND, tslBuildMapSurfaceMaterialNodes,
  type DecalBlendBindings, type GlassBindings, type HeightBlendBindings, type MapShadowHooks,
  type MapSharedPassUniforms, type MapSurfaceShaderConfig, type MaskBlendBindings,
  type TwoTextureBindings,
} from './mapSceneShaders';
import { textureAnisotropy, type AnisotropyRenderer } from './mapSceneTextures';
import {
  bindSurfaceMaps, SURFACE_CHANNEL, SURFACE_UV_SET,
  type MapParallaxUniforms, type SurfaceResponseBindings,
} from './mapSurfaceResponse';
import {
  WATER_SHADER_KIND, type WaterOpaqueSceneUniforms, type WaterShaderUniforms,
} from './mapWaterShader';
import {
  bindBorderRoughness, bindWetness, heightArrayLayers,
  type BorderRoughnessBindings, type WetnessBindings,
} from './mapWetness';

export type { WaterOpaqueSceneUniforms } from './mapWaterShader';
export type { MapShadowHooks, MapSharedPassUniforms } from './mapSceneShaders';

/** What the surfaces of one pass (the map, or its 3D skybox) are drawn with. */
export interface SurfacePass {
  readonly textures: MapScene['textures'];
  readonly materials: MapScene['materials'];
  /** This renderer's upload of a scene texture. */
  readonly texture: (index: number, srgb: boolean) => Texture;
  heightArray?(indices: readonly number[]): Texture;
  readonly white: Texture;
  readonly fullMask: Texture;
  readonly whiteOcclusion: ReadonlySet<number>;
  /** Shared TSL uniform nodes (sun, tonemap, lightmap, IBL, fog, POM, clip plane, shadow hooks). */
  readonly shared: MapSharedPassUniforms;
  readonly reflective: boolean;
  readonly fog?: boolean;
  readonly fogOwnCube?: boolean;
  readonly placementOpacity?: UniformNode<'float', number>;
  /** Null for the 3D skybox: the cutaway does not cut the backdrop. */
  readonly clipping: Plane[] | null;
  readonly grid: { readonly origin: readonly [number, number, number]; readonly step: readonly [number, number, number] };
  /** World units per Source unit: one, but the sky camera's scale in the 3D skybox. */
  readonly worldScale: number;
  readonly sky: boolean;
  readonly waterOpaqueScene?: WaterOpaqueSceneUniforms;
  readonly waterBlueNoise?: TextureNode;
  readonly wetWeather?: MapScene['lighting']['wetWeather'];
  readonly packedWetWaves?: number;
  readonly foliageVolumes?: readonly Data3DTexture[];
  /** Optional Phase 2 shadow/dynamic light hook overrides for this pass. */
  readonly shadowHooks?: MapShadowHooks;
}

export type MapMaterialPass = SurfacePass;

export interface SurfaceMaterialMeta {
  readonly featureFlags: Readonly<Record<string, string | number | boolean>>;
  readonly mapTexture: Texture;
  readonly tintMaskTexture: Texture | null;
  readonly uvTransform: UniformNode<'vec4', Vector4>;
  readonly surface: SurfaceResponseBindings;
  readonly wetness: WetnessBindings | null;
  readonly borderRoughness: BorderRoughnessBindings | null;
  readonly mipCoverage: MipCoverageUniforms | null;
  readonly water: WaterShaderUniforms | null;
  readonly waterOpaqueScene: WaterOpaqueSceneUniforms | null;
  readonly waterRefractionLimit: UniformNode<'float', number> | null;
  readonly ownedTextures: readonly Texture[];
}

export interface SurfaceMaterial {
  readonly material: MeshBasicNodeMaterial;
  /** Present where the surface moves. */
  readonly setTime: ((seconds: number) => void) | null;
  readonly featureFlags: Readonly<Record<string, string | number | boolean>>;
  readonly needsPaint: boolean;
  readonly needsSecondUv: boolean;
  readonly needsColor: boolean;
  readonly animatedFoliage: boolean;
  readonly foliageVertexLighting: boolean;
  readonly programKey: string;
}

export const isBlended = ({ alpha }: MapMaterial): boolean =>
  alpha !== MAP_ALPHA_MODE.opaque && alpha !== MAP_ALPHA_MODE.cutout;

const MAP_MATERIAL_CONFIG = {
  overlayPolygonOffsetFactor: -1,
  overlayPolygonOffsetUnits: -4,
  defaultReflectance: 0.04,
  defaultWaterRefractionLimit: 0.1,
  identityAffine: [1, 0, 0, 0, 1, 0] as const,
  identityColorMatrix: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0] as const,
  facingZeroZEpsilon: 0.0001,
  disabledBorderColorMode: -1,
  waveOctaveCount: 4,
  userDataKey: 'surfaceMeta',
} as const;

const MASK_SOFTNESS_SOURCE = {
  constant: 'constant',
  maskRed: 'maskRed',
  paintAlpha: 'paintAlpha',
} as const;

const MAP_FEATURE_FLAG = {
  vertexNormal: 'MAP_VERTEX_NORMAL',
  lightLightmap: 'MAP_LIGHT_LIGHTMAP',
  lightVertex: 'MAP_LIGHT_VERTEX',
  bakedLocalLights: 'MAP_BAKED_LOCAL_LIGHTS',
  pixelProbes: 'MAP_PIXEL_PROBES',
  keepBackfaceNormal: 'MAP_KEEP_BACKFACE_NORMAL',
  foliageSurface: 'MAP_FOLIAGE_SURFACE',
  transmissive: 'MAP_TRANSMISSIVE',
  bakedTransmissiveShadows: 'MAP_BAKED_TRANSMISSIVE_SHADOWS',
  transmissiveAlbedo: 'MAP_TRANSMISSIVE_ALBEDO',
  foliageWind: 'MAP_FOLIAGE_WIND',
  foliageVertexLighting: 'MAP_FOLIAGE_VERTEX_LIGHTING',
  directionalLightmap: 'MAP_DIRECTIONAL_LIGHTMAP',
  localReflection: 'MAP_LOCAL_REFLECTION',
  environmentBrdf: 'MAP_ENVIRONMENT_BRDF',
  wetness: 'MAP_WETNESS',
  borderRoughness: 'MAP_BORDER_ROUGHNESS',
  surfaceLayers: 'MAP_SURFACE_LAYERS',
  tintMask: 'MAP_TINT_MASK',
  glass: 'MAP_GLASS',
  parallax: 'MAP_PARALLAX',
  water: 'MAP_WATER',
  waterOpaqueScene: 'MAP_WATER_OPAQUE_SCENE',
  waterFlow: 'MAP_WATER_FLOW',
  waterSsr: 'MAP_WATER_SSR',
  waterDebris: 'MAP_WATER_DEBRIS',
  waterFoam: 'MAP_WATER_FOAM',
  waterCaustics: 'MAP_WATER_CAUSTICS',
  blendHeight: 'MAP_BLEND_HEIGHT',
  layers: 'MAP_LAYERS',
  blendMask: 'MAP_BLEND_MASK',
  decal: 'MAP_DECAL',
  fog: 'MAP_FOG',
} as const;

function makeAffineRowPair(affine: readonly number[] | undefined): readonly [UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>] {
  const [a, b, tx, c, d, ty] = affine ?? MAP_MATERIAL_CONFIG.identityAffine;
  return [uniform(new Vector3(a, b, tx)), uniform(new Vector3(c, d, ty))];
}

function isAnisotropyRenderer(renderer: unknown): renderer is AnisotropyRenderer {
  return typeof renderer === 'object' && renderer !== null
    && 'getMaxAnisotropy' in renderer && typeof renderer.getMaxAnisotropy === 'function';
}

function isFoliageCoverageRenderer(renderer: unknown): renderer is FoliageCoverageRenderer {
  return typeof renderer === 'object' && renderer !== null
    && 'getRenderTarget' in renderer && typeof renderer.getRenderTarget === 'function'
    && 'samples' in renderer && typeof renderer.samples === 'number';
}

function buildHeightBlend(
  blend: Extract<MapBlend, { kind: typeof MAP_BLEND_KIND.height }>,
  pass: SurfacePass,
  packed: readonly number[],
  mapTexNode: TextureNode,
  trackTex: (tex: Texture) => TextureNode,
): { readonly bindings: HeightBlendBindings; readonly borderRoughness: BorderRoughnessBindings | null } {
  const { layers, overlay } = blend;
  const packedTextures = [...new Set(packed.map((index) => layers[index]!.height))];
  const heightArrayNode = packedTextures.length > 1 ? trackTex(pass.heightArray!(packedTextures)) : null;

  const layerColors: (TextureNode | null)[] = [mapTexNode, null, null];
  const layerHeights: (TextureNode | null)[] = [null, null, null];
  const heightSlices: number[] = [-1, -1, -1];
  const colorByIndex = new Map<number, TextureNode>([[layers[0]!.texture, mapTexNode]]);
  const heightByIndex = new Map<number, TextureNode>();

  for (const [index, layer] of layers.entries()) {
    if (index > 0) {
      let node = colorByIndex.get(layer.texture);
      if (node === undefined) {
        node = trackTex(pass.texture(layer.texture, true));
        colorByIndex.set(layer.texture, node);
      }
      layerColors[index] = node;
    }
    const slice = packedTextures.length > 1 ? packedTextures.indexOf(layer.height) : -1;
    if (slice !== -1) {
      heightSlices[index] = slice;
    } else {
      let node = heightByIndex.get(layer.height);
      if (node === undefined) {
        node = trackTex(pass.texture(layer.height, false));
        heightByIndex.set(layer.height, node);
      }
      layerHeights[index] = node;
    }
  }

  const [u0, v0] = makeAffineRowPair(layers[0]!.uv);
  const [u1, v1] = makeAffineRowPair(layers[1]?.uv);
  const [u2, v2] = makeAffineRowPair(layers[2]?.uv);
  const [u3, v3] = makeAffineRowPair(overlay?.uv);
  const layerSet: readonly [number, number, number, number] = [
    layers[0]!.uvSet,
    layers[1]?.uvSet ?? SURFACE_UV_SET.primary,
    layers[2]?.uvSet ?? SURFACE_UV_SET.primary,
    overlay?.uvSet ?? SURFACE_UV_SET.primary,
  ];

  const makeLayerVec4 = (i: number, fn: (l: MapLayer) => readonly [number, number, number, number]) => {
    const layer = layers[i];
    return uniform(new Vector4(...(layer ? fn(layer) : [0, 0, 0, 0])));
  };
  const makePerLayerVec4 = (fn: (l: MapLayer) => readonly [number, number, number, number]) =>
    [makeLayerVec4(0, fn), makeLayerVec4(1, fn), makeLayerVec4(2, fn)] as const;

  const makeMatrixRows = (get: (l: MapLayer) => readonly number[]) => {
    const out: UniformNode<'vec4', Vector4>[] = [];
    for (let i = 0; i < 3; i += 1) {
      const layer = layers[i];
      const m = layer ? get(layer) : MAP_MATERIAL_CONFIG.identityColorMatrix;
      out.push(
        uniform(new Vector4(m[0], m[1], m[2], m[3])),
        uniform(new Vector4(m[4], m[5], m[6], m[7])),
        uniform(new Vector4(m[8], m[9], m[10], m[11])),
      );
    }
    return out;
  };

  const makeRes = (i: number) => {
    const layer = layers[i];
    if (layer === undefined) return uniform(new Vector2(1, 1));
    const mip = pass.textures[layer.height]?.mips[0];
    return uniform(new Vector2(mip?.width ?? 1, mip?.height ?? 1));
  };

  const makeFacingNode = (f: MapLayer['facing'] | null) => {
    if (f === null) return uniform(new Vector4(0, 0, 1, 0));
    const [x, y, z] = f.direction;
    const n = new Vector3(x, y, z === 0 ? MAP_MATERIAL_CONFIG.facingZeroZEpsilon : z).normalize();
    return uniform(new Vector4(n.x, n.y, n.z, 1));
  };
  const makeFacingRange = (f: MapLayer['facing'] | null) => uniform(new Vector2(f?.spread ?? 0, f?.softness ?? 1));
  const facing1 = layers[1]?.facing ?? null;
  const facing2 = layers[2]?.facing ?? null;
  const facingNodes = [makeFacingNode(facing1), makeFacingNode(facing2)] as const;
  const facingRange = [makeFacingRange(facing1), makeFacingRange(facing2)] as const;

  // Bind layer borders (color + roughness)
  const borderColors = [layers[1]?.borderColor, layers[2]?.borderColor] as const;
  const hasBorderColor = borderColors.some(Boolean);
  const borderLayers = hasBorderColor
    ? layers.map((layer) => layer.borderRoughness != null || layer.borderColor === undefined
      ? layer
      : { ...layer, borderRoughness: { ...layer.borderColor, roughness: 0 } })
    : layers;
  const borderRoughness = bindBorderRoughness(borderLayers);

  const disabledBorderColor = [1, 1, 1, MAP_MATERIAL_CONFIG.disabledBorderColorMode] as const;
  const borderColorNodes = hasBorderColor
    ? [
      uniform(new Vector4(...(borderColors[0] ? [...borderColors[0].tint, borderColors[0].mode] : disabledBorderColor))),
      uniform(new Vector4(...(borderColors[1] ? [...borderColors[1].tint, borderColors[1].mode] : disabledBorderColor))),
    ] as const
    : null;
  const borderRoughnessEnabled = hasBorderColor
    ? uniform(new Vector2(Number(layers[1]?.borderRoughness != null), Number(layers[2]?.borderRoughness != null)))
    : null;

  const bindings: HeightBlendBindings = {
    kind: MAP_BLEND_KIND.height,
    layerCount: layers.length,
    newBlending: blend.newBlending,
    layerColors,
    layerHeights,
    heightArray: heightArrayNode,
    heightSlices,
    overlayMap: overlay === null ? null : trackTex(pass.texture(overlay.texture, true)),
    overlayLayerStrength: overlay === null ? null : uniform(new Vector3(...overlay.layerStrength)),
    overlayMaskStrength: overlay === null ? null : uniform(new Vector3(...overlay.maskStrength)),
    overlayContrast: overlay === null ? null : uniform(new Vector2(overlay.darkness, overlay.brightness)),
    layerRowU: [u0, u1, u2, u3],
    layerRowV: [v0, v1, v2, v3],
    layerSet,
    heightBand: makePerLayerVec4((l) => [l.heightScale, l.heightZero, l.softness, l.maskWithHeight]),
    heightResolution: [makeRes(0), makeRes(1), makeRes(2)],
    blendDistanceSoftness: uniform(layers[0]!.distanceSoftness ?? 1),
    layerMix: makePerLayerVec4((l) => [l.underlying, l.colorOverlay, l.colorReplace, l.modelTint ? 1 : 0]),
    layerMask: makePerLayerVec4((l) => [l.tintMask[0], l.tintMask[1], l.vertexColorMode, 0]),
    correctRows: makeMatrixRows((l) => l.correct ?? MAP_MATERIAL_CONFIG.identityColorMatrix),
    tintedRows: makeMatrixRows((l) => l.tinted),
    facing: facingNodes,
    facingRange,
    modelTintAmount: uniform(blend.modelTintAmount),
    colorTint: uniform(new Vector3(...blend.colorTint)),
    borderColor: borderColorNodes,
    borderRoughnessEnabled,
  };

  return { bindings, borderRoughness };
}

function buildMaskBlend(
  blend: Extract<MapBlend, { kind: typeof MAP_BLEND_KIND.mask }>,
  pass: SurfacePass,
  trackTex: (tex: Texture) => TextureNode,
): MaskBlendBindings {
  const { mask } = blend;
  const [u0, v0] = makeAffineRowPair(blend.layer1Uv);
  const [u1, v1] = makeAffineRowPair(blend.layer2Uv);
  const [u2, v2] = makeAffineRowPair(mask?.uv);
  return {
    kind: MAP_BLEND_KIND.mask,
    layerColor2: trackTex(pass.texture(blend.layer2, true)),
    tint1: uniform(new Vector3(...blend.tint1)),
    tint2: uniform(new Vector3(...blend.tint2)),
    layerRowU: [u0, u1, u2],
    layerRowV: [v0, v1, v2],
    mask: mask === null ? null : {
      blendMask: trackTex(pass.texture(mask.texture, false)),
      maskChannel: uniform(new Vector4(
        mask.channel === SURFACE_CHANNEL.r ? 1 : 0,
        mask.channel === SURFACE_CHANNEL.g ? 1 : 0,
        0,
        mask.channel === SURFACE_CHANNEL.a ? 1 : 0,
      )),
      maskSoftness: uniform(new Vector3(
        mask.softness.source === MASK_SOFTNESS_SOURCE.constant ? mask.softness.value : 0,
        mask.softness.source === MASK_SOFTNESS_SOURCE.maskRed ? 1 : 0,
        mask.softness.source === MASK_SOFTNESS_SOURCE.paintAlpha ? 1 : 0,
      )),
      border: uniform(new Vector3(
        mask.border?.offset ?? 0,
        mask.border?.softness ?? 1,
        mask.border?.strength ?? 0,
      )),
      borderTint: uniform(new Vector3(...(mask.border?.tint ?? [1, 1, 1]))),
    },
  };
}

function buildWaterUniforms(
  water: MapWater,
  debris: boolean,
  pass: SurfacePass,
  surface: SurfaceResponseBindings,
  refractionLimit: UniformNode<'float', number>,
  skyboxFade: MapWater['skyboxFade'],
  trackTex: (tex: Texture) => TextureNode,
): WaterShaderUniforms {
  const wavesTexture = pass.texture(water.waves, false);
  const shared = {
    wavesMap: trackTex(wavesTexture),
    wavesTexture,
    waterTime: uniform(0),
    waterColumn: uniform(new Vector4(water.depth, water.maxDepth, water.fogStrength, water.decayStrength)),
    waterOptics: uniform(new Vector2(water.planeOffset / pass.worldScale, water.glossiness)),
    waterBody: uniform(new Vector3(water.fogShadowStrength, water.darkening, pass.worldScale)),
    fogColor: uniform(new Vector3(...water.fogColor)),
    waterGlint: uniform(new Vector4(water.reflectance, water.fresnelExponent, water.specularPower, water.debrisReflectance)),
    waterRefractionLimit: refractionLimit,
  };

  const shader = water.shader;
  if (shader.kind === WATER_SHADER_KIND.flow) {
    return {
      ...shared,
      kind: WATER_SHADER_KIND.flow,
      waterFlowMap: trackTex(pass.texture(shader.flowMap, false)),
      waterNoiseMap: trackTex(pass.texture(shader.noiseMap, false)),
      waterFlowScale: uniform(new Vector4(shader.worldPositionScale, shader.worldUvScale, shader.normalUvScale, shader.noiseUvScale)),
      waterFlowTiming: uniform(new Vector4(shader.timeScale, shader.phaseInterval, shader.scrollDistance, shader.lerpExponent)),
      waterFlowBump: uniform(new Vector4(shader.noiseStrength, shader.bumpStrength, shader.refractionAmount, shader.clipAdjustment)),
      waterFlowDepth: uniform(new Vector2(shader.depthStart, shader.depthEnd)),
      waterRefractionTint: uniform(new Vector3(...shader.refractionTint)),
      waterFlowReflectionDirection: uniform(new Vector3(...shader.reflectionDirection)),
      waterFlowReflection: uniform(new Vector4(...shader.reflectionColor, shader.reflectionPower)),
    };
  }

  const [, , high] = water.frequencyWeights;
  const [rough, roughest] = water.roughness;
  const octaves = waveOctaves(water).map(([x, y, z, w]) => new Vector4(x, y, z, w));
  const waveOffsetData = [new Vector2(), new Vector2(), new Vector2(), new Vector2()];
  const ssr = shader.ssr;
  const effects = surface.waterEffects;

  return {
    ...shared,
    kind: WATER_SHADER_KIND.fancy,
    waveOctave: uniformArray(octaves, 'vec4'),
    waveOffset: uniformArray(waveOffsetData, 'vec2'),
    waveOffsetData,
    waveIterations: uniform(water.iterations, 'int'),
    waveShape: uniform(new Vector4(high, water.sharpness, water.phaseOffset, water.normalStrength)),
    waterRoughness: uniform(new Vector2(pass.sky ? roughest : rough, roughest)),
    decayColor: uniform(new Vector3(...water.decayColor)),
    waterWaveOptics: uniform(new Vector4(shader.wavesHeightOffset, shader.reflectionDistanceEffect, shader.wavesNormalJitter, shader.edgeShapeEffect)),
    waterSurface: uniform(new Vector4(shader.edgeHardness, shader.debrisWobble, shader.cubeIntensity, shader.environmentBrightness)),
    waterCubeRoughness: uniform(new Vector2(shader.cubeRoughness[0], shader.cubeRoughness[1])),
    waterSpecular: uniform(new Vector4(shader.specularNormalMultiple, shader.specularBloomThreshold, shader.specularBloomStrength, shader.debrisOilyness)),
    waterBlueNoise: pass.waterBlueNoise ?? trackTex(pass.white),
    ssr: ssr === null ? null : {
      waterSSRSteps: uniform(ssr.steps, 'int'),
      waterSSRTrace: uniform(new Vector4(ssr.stepSize, ssr.jitter, ssr.thickness, ssr.brightness)),
      waterSSRBoost: uniform(new Vector2(ssr.boostThreshold, ssr.boost)),
    },
    debris: !debris ? null : {
      debrisMap: trackTex(pass.texture(water.debris!, true)),
      debrisShape: uniform(new Vector4(water.debrisRange[0], water.debrisRange[1], water.debrisScale, water.debrisSharpness)),
      debrisTint: uniform(new Vector3(...water.debrisTint)),
    },
    debrisNormal: effects?.debrisNormal ?? null,
    foam: effects?.foam ?? null,
    caustics: effects?.caustics ?? null,
    skyboxFade: skyboxFade === undefined ? null : {
      waterFadeBounds: uniform(new Vector4(
        skyboxFade.min[0],
        skyboxFade.min[1],
        1 / (skyboxFade.max[0] - skyboxFade.min[0]),
        1 / (skyboxFade.max[1] - skyboxFade.min[1]),
      )),
      waterFadeRange: uniform(skyboxFade.range),
    },
  };
}

export function createSurfaceMaterial(batch: MapBatch, pass: SurfacePass, gridDiagonal: number): SurfaceMaterial {
  const data = pass.materials[batch.material]!;
  const { alpha, blend, water, response } = data;
  const glass = response?.glass ?? null;
  const parallax = response?.parallax ?? null;
  const blended = isBlended(data);
  const solidOverlay = batch.overlay && !blended;

  const ownedTexturesSet = new Set<Texture>();
  const textureNodesMap = new Map<Texture, TextureNode>();
  const trackTex = (tex: Texture): TextureNode => {
    ownedTexturesSet.add(tex);
    let node = textureNodesMap.get(tex);
    if (node === undefined) {
      node = texture(tex);
      textureNodesMap.set(tex, node);
    }
    return node;
  };

  // A mod2x texel is a factor around its 0.5 midpoint, not a colour.
  const colour = data.texture === null ? pass.white : pass.texture(data.texture, alpha !== MAP_ALPHA_MODE.mod2x);
  const mapTexNode = trackTex(colour);

  const material = new MeshBasicNodeMaterial({
    side: data.twoSided ? DoubleSide : FrontSide,
    transparent: blended || batch.overlay,
    forceSinglePass: solidOverlay,
    depthWrite: !blended,
    opacity: blended ? data.opacity : 1,
    alphaTest: alpha === MAP_ALPHA_MODE.cutout ? data.alphaCutoff : 0,
    polygonOffset: batch.overlay,
    polygonOffsetFactor: MAP_MATERIAL_CONFIG.overlayPolygonOffsetFactor,
    polygonOffsetUnits: MAP_MATERIAL_CONFIG.overlayPolygonOffsetUnits,
    toneMapped: false,
  });
  if (pass.clipping !== null) material.clippingPlanes = pass.clipping;
  if (alpha === MAP_ALPHA_MODE.additive) material.blending = AdditiveBlending;
  if (alpha === MAP_ALPHA_MODE.multiply || alpha === MAP_ALPHA_MODE.mod2x || solidOverlay) {
    material.blending = CustomBlending;
    material.blendSrc = solidOverlay ? OneFactor : DstColorFactor;
    material.blendDst = alpha === MAP_ALPHA_MODE.mod2x ? SrcColorFactor : ZeroFactor;
    material.blendSrcAlpha = ZeroFactor;
    material.blendDstAlpha = OneFactor;
  }

  const shared = pass.shadowHooks !== undefined
    ? { ...pass.shared, shadowHooks: { ...pass.shared.shadowHooks, ...pass.shadowHooks } }
    : pass.shared;

  const debris = water !== null && water.debris !== null && !pass.sky;
  const skyboxFade = pass.waterBlueNoise === undefined ? undefined : water?.skyboxFade;
  const hasWaterOpaqueScene = water !== null && pass.waterOpaqueScene !== undefined;

  const volumes = pass.foliageVolumes;
  const surface = bindSurfaceMaps(data, batch, pass.texture, pass.whiteOcclusion, {
    ...(volumes === undefined ? {} : { windVolume: (index: number) => volumes[index]! }),
    materialTime: shared.mapMaterialTime,
    windDirection: shared.foliageWindDirection,
    windStrength: shared.foliageWindStrength,
    hasWaterDebris: debris,
    hasWaterOpaqueScene,
  });
  for (const [tex, node] of surface.textureNodes) {
    ownedTexturesSet.add(tex);
    if (!textureNodesMap.has(tex)) textureNodesMap.set(tex, node);
  }

  const layeredReflection = blend?.kind === MAP_BLEND_KIND.height && (
    blend.layers.length === 1
    || (data.wetness != null && (pass.wetWeather?.coverage ?? 1) > 0 && (pass.wetWeather?.drying ?? 0) < 1)
    || blend.layers.some(({ borderRoughness }) => borderRoughness != null)
  );
  const packedHeights = layeredReflection && pass.heightArray !== undefined
    ? heightArrayLayers(blend.layers, pass.textures)
    : [];

  const canPackWetWaves =
    pass.reflective && layeredReflection && pass.packedWetWaves !== undefined && data.wetness?.waves === pass.packedWetWaves;
  const wetness = bindWetness(
    data.wetness,
    pass.wetWeather,
    pass.texture,
    textureNodesMap,
    canPackWetWaves ? pass.packedWetWaves : undefined,
  );
  if (wetness?.wetWavesTexture != null) ownedTexturesSet.add(wetness.wetWavesTexture);
  if (wetness?.height != null) ownedTexturesSet.add(wetness.height.texture);

  const wet = wetness !== null;
  const hasNormal = surface.hasNormal;
  const foliage = surface.foliageShading.isFoliage;
  const transmissive = surface.foliageShading.transmissive !== null;
  const keepBackfaceNormal = data.twoSided && data.dontFlipBackfaceNormals === true;
  const hasPixelProbes = (foliage || transmissive || (data.twoSided && data.dontFlipBackfaceNormals !== true))
    && batch.lightmapUvs === null
    && batch.light !== null
    && shared.foliageProbes !== null;
  const hasDirectionalLightmap = !foliage && batch.lightmapUvs !== null && shared.lightmap?.directionalMap != null && hasNormal;
  const specularAA = alpha === MAP_ALPHA_MODE.cutout && hasNormal;

  const hasLocalReflection =
    pass.reflective && (
      water !== null
      || glass !== null
      || (
        !pass.sky
        && !batch.overlay
        && (alpha === MAP_ALPHA_MODE.opaque || ((foliage || wet) && alpha === MAP_ALPHA_MODE.cutout))
        && (blend === null || layeredReflection)
        && ((response !== undefined && (response.metalness > 0 || response.metalnessTexture)) || hasNormal || wet)
      )
    );
  const useEnvironmentBrdf = hasLocalReflection && !foliage && water === null && glass === null && shared.mapBrdf !== null;
  const packEnvironmentBrdf = useEnvironmentBrdf && layeredReflection && shared.mapIblBrdfStart !== null;
  const packWetWaves = hasLocalReflection && canPackWetWaves && wet && shared.wetWavesRegion !== null;

  const receivesLocalLights = !pass.sky
    && !data.unlit
    && water?.shader.kind !== WATER_SHADER_KIND.flow
    && (batch.lightmapUvs !== null || (water === null && !blended))
    && shared.localLights !== null;

  const metal = response !== undefined && (response.metalness > 0 || response.metalnessTexture)
    && blend === null && water === null && glass === null && alpha === MAP_ALPHA_MODE.opaque;

  const layered = blend?.kind === MAP_BLEND_KIND.height || blend?.kind === MAP_BLEND_KIND.mask;
  const twoTextureData = data.twoTexture;
  const base = layered || twoTextureData !== undefined
    ? { uvScale: [1, 1] as Pair, uvOffset: [0, 0] as Pair, scroll: data.scroll, animation: null }
    : data;
  const top = data.texture === null ? undefined : pass.textures[data.texture]?.mips[0];
  const size: Pair = [top?.width ?? 1, top?.height ?? 1];
  const uvTransformVec = new Vector4(...baseUvTransform(batch.uvOrigin, batch.uvStep, base, size, 0));
  const uvTransform = uniform(uvTransformVec);
  const uv2Transform = uniform(
    batch.uvs2 === null
      ? new Vector4(0, 0, 0, 0)
      : new Vector4(batch.uvs2.step[0], batch.uvs2.step[1], batch.uvs2.origin[0], batch.uvs2.origin[1]),
  );

  const moving = base.animation !== null || base.scroll[0] !== 0 || base.scroll[1] !== 0;
  const surfaceMotionVec = moving && !layered && (surface.surfaceLayerCount > 0 || wet) ? new Vector4(1, 1, 0, 0) : null;
  const surfaceMotion = surfaceMotionVec === null ? null : uniform(surfaceMotionVec);

  let blendBindings: HeightBlendBindings | MaskBlendBindings | DecalBlendBindings | null = null;
  let borderRoughness: BorderRoughnessBindings | null = null;
  if (blend?.kind === MAP_BLEND_KIND.height) {
    const built = buildHeightBlend(blend, pass, packedHeights, mapTexNode, trackTex);
    blendBindings = built.bindings;
    borderRoughness = built.borderRoughness;
  } else if (blend?.kind === MAP_BLEND_KIND.mask) {
    blendBindings = buildMaskBlend(blend, pass, trackTex);
  } else if (blend?.kind === MAP_BLEND_KIND.decal) {
    blendBindings = {
      kind: MAP_BLEND_KIND.decal,
      decalMap: trackTex(pass.texture(blend.texture, true)),
      decalMultiply: uniform(blend.multiply ? 1 : 0),
    };
  }

  let twoTextureBindings: TwoTextureBindings | null = null;
  if (twoTextureData !== undefined) {
    const [u0, v0] = makeAffineRowPair(twoTextureData.primaryUv);
    const [u1, v1] = makeAffineRowPair(twoTextureData.secondaryUv);
    twoTextureBindings = {
      layerRowU: [u0, u1],
      layerRowV: [v0, v1],
      mapSecondTexture: trackTex(pass.texture(twoTextureData.texture, true)),
      mapPrimaryUvRate: uniform(new Vector2(...(twoTextureData.offsetRate ?? [0, 0]))),
    };
  }

  const tintMaskTexture = data.tintMask === null ? null : pass.texture(data.tintMask, false);
  const tintMaskNode = tintMaskTexture === null ? null : trackTex(tintMaskTexture);

  const glassBindings: GlassBindings | null = glass === null ? null : {
    mapGlassTint: trackTex(glass.tint === null ? pass.white : pass.texture(glass.tint, true)),
    mapGlassOpacity: uniform(new Vector2(glass.opacityRange[0], glass.opacityRange[1])),
    mapGlassRoughness: uniform(glass.roughness),
  };

  const parallaxBindings: MapParallaxUniforms | null = parallax === null ? null : {
    mapParallaxMaskTexture: trackTex(pass.texture(parallax.mask, false)),
    mapParallaxLayer1: trackTex(pass.texture(parallax.layers[0].color, true)),
    mapParallaxLayer2: trackTex(pass.texture(parallax.layers[1].color, true)),
    mapParallaxShape0: uniform(new Vector4(parallax.layers[0].offset, parallax.layers[0].refraction, parallax.layers[0].blur[0], parallax.layers[0].blur[1])),
    mapParallaxShape1: uniform(new Vector4(parallax.layers[1].offset, parallax.layers[1].refraction, parallax.layers[1].blur[0], parallax.layers[1].blur[1])),
    mapParallaxTint0: uniform(new Vector3(...parallax.layers[0].emissive)),
    mapParallaxTint1: uniform(new Vector3(...parallax.layers[1].emissive)),
    mapParallaxFresnel: uniform(parallax.emissiveFresnel),
  };

  const waterRefractionLimit = water === null ? null : uniform(response?.waterRefractionLimit ?? MAP_MATERIAL_CONFIG.defaultWaterRefractionLimit);
  const waterBindings = water === null
    ? null
    : buildWaterUniforms(water, debris, pass, surface, waterRefractionLimit!, skyboxFade, trackTex);

  const mipCoverage = alpha === MAP_ALPHA_MODE.cutout && (data.alphaCutoffs?.length ?? 0) > 1
    ? mipCoverageUniforms(colour, data.alphaCutoffs!)
    : null;
  const alphaEdgeStrength = data.alphaEdgeStrength === undefined ? null : uniform(data.alphaEdgeStrength);

  const needsPaint = water !== null || blend?.kind === MAP_BLEND_KIND.height || blend?.kind === MAP_BLEND_KIND.mask || wet;
  const needsSecondUv = surface.needsSecondUv
    || blend?.kind === MAP_BLEND_KIND.decal
    || (blend?.kind === MAP_BLEND_KIND.height && (
      blend.layers.some(({ uvSet }) => uvSet === SURFACE_UV_SET.secondary)
      || blend.overlay?.uvSet === SURFACE_UV_SET.secondary
    ));
  const animatedFoliage = surface.foliageWind !== null;
  const foliageVertexLighting = surface.foliageShading.vertexLighting !== null;
  const needsColor = blend?.kind === MAP_BLEND_KIND.height || animatedFoliage || foliageVertexLighting;
  const needsGrid = blend?.kind === MAP_BLEND_KIND.height || wet || surface.needsProjected;

  const surfaceWithWetGrid: SurfaceResponseBindings = wet && surface.surfaceUvGrid === null
    ? {
      ...surface,
      surfaceLayerCount: Math.max(surface.surfaceLayerCount, 1),
      surfaceUvGrid: uniform(new Vector4(batch.uvStep[0], batch.uvStep[1], batch.uvOrigin[0], batch.uvOrigin[1])),
    }
    : surface;

  const wantsAlphaToCoverage = alpha === MAP_ALPHA_MODE.cutout && foliage && !shared.mapDepthOnly.value;

  const buildNodes = (alphaToCoverage: boolean) => {
    const shaderConfig: MapSurfaceShaderConfig = {
      shared,
      mapTex: mapTexNode,
      alpha,
      alphaTest: uniform(alpha === MAP_ALPHA_MODE.cutout ? data.alphaCutoff : 0),
      opacity: uniform(blended ? data.opacity : 1),
      alphaToCoverage,
      mipCoverage,
      alphaEdgeStrength,
      uvTransform,
      uv2Transform,
      depthLift: uniform(batch.overlay ? gridDiagonal * (blended ? 2 : 1) : 0),
      mapReflectance: uniform(response?.reflectance ?? MAP_MATERIAL_CONFIG.defaultReflectance),
      placementOpacity: pass.placementOpacity ?? null,
      clippingEnabled: pass.clipping !== null,
      hasVertexNormal: batch.normals != null,
      keepBackfaceNormal,
      hasLightmap: batch.lightmapUvs !== null,
      hasVertexLight: batch.light !== null,
      receivesLocalLights,
      hasPixelProbes,
      hasFog: Boolean(pass.fog),
      fogOwnCube: Boolean(pass.fogOwnCube),
      hasLocalReflection,
      useEnvironmentBrdf,
      packEnvironmentBrdf,
      packWetWaves,
      hasDirectionalLightmap,
      specularAA,
      skyCopy: pass.sky,
      hasPaint: needsPaint,
      hasSecondUv: needsSecondUv,
      gridOrigin: needsGrid ? uniform(new Vector3(...pass.grid.origin)) : null,
      gridStep: needsGrid ? uniform(new Vector3(...pass.grid.step)) : null,
      tintMask: tintMaskNode,
      metalness: metal ? { fromTextureAlpha: response.metalnessTexture, value: uniform(response.metalness) } : null,
      blend: blendBindings,
      twoTexture: twoTextureBindings,
      surface: surfaceWithWetGrid,
      surfaceMotion,
      wetness,
      borderRoughness,
      glass: glassBindings,
      parallax: parallaxBindings,
      water: waterBindings,
      waterOpaqueScene: hasWaterOpaqueScene ? pass.waterOpaqueScene : null,
      waterOptics: waterBindings?.waterOptics ?? null,
    };
    return tslBuildMapSurfaceMaterialNodes(shaderConfig);
  };

  const initialNodes = buildNodes(false);
  material.vertexNode = initialNodes.vertexNode;
  material.outputNode = initialNodes.fragmentNode;

  if (wantsAlphaToCoverage || mipCoverage !== null) {
    material.onBeforeRender = (renderer) => {
      if (mipCoverage !== null && isAnisotropyRenderer(renderer)) {
        mipCoverage.mapAlphaAnisotropy.value = textureAnisotropy(colour, renderer);
      }
      if (wantsAlphaToCoverage && isFoliageCoverageRenderer(renderer)) {
        const enabled = foliageCoverageAvailable(renderer);
        if (material.alphaToCoverage !== enabled) {
          material.alphaToCoverage = enabled;
          const updated = buildNodes(enabled);
          material.vertexNode = updated.vertexNode;
          material.outputNode = updated.fragmentNode;
          material.needsUpdate = true;
        }
      }
    };
  }

  const featureFlags: Record<string, string | number | boolean> = {};
  if (batch.normals != null) featureFlags[MAP_FEATURE_FLAG.vertexNormal] = true;
  if (batch.lightmapUvs !== null) featureFlags[MAP_FEATURE_FLAG.lightLightmap] = true;
  if (batch.light !== null) featureFlags[MAP_FEATURE_FLAG.lightVertex] = true;
  if (receivesLocalLights) featureFlags[MAP_FEATURE_FLAG.bakedLocalLights] = true;
  if (hasPixelProbes) featureFlags[MAP_FEATURE_FLAG.pixelProbes] = true;
  if (keepBackfaceNormal) featureFlags[MAP_FEATURE_FLAG.keepBackfaceNormal] = true;
  if (foliage) featureFlags[MAP_FEATURE_FLAG.foliageSurface] = true;
  if (transmissive) featureFlags[MAP_FEATURE_FLAG.transmissive] = true;
  if (surface.foliageShading.transmissive?.disableShadows) featureFlags[MAP_FEATURE_FLAG.bakedTransmissiveShadows] = true;
  if (surface.foliageShading.transmissive?.useAlbedo) featureFlags[MAP_FEATURE_FLAG.transmissiveAlbedo] = true;
  if (animatedFoliage) featureFlags[MAP_FEATURE_FLAG.foliageWind] = true;
  if (foliageVertexLighting) featureFlags[MAP_FEATURE_FLAG.foliageVertexLighting] = true;
  if (hasDirectionalLightmap) featureFlags[MAP_FEATURE_FLAG.directionalLightmap] = true;
  if (hasLocalReflection) featureFlags[MAP_FEATURE_FLAG.localReflection] = true;
  if (useEnvironmentBrdf) featureFlags[MAP_FEATURE_FLAG.environmentBrdf] = true;
  if (wet) featureFlags[MAP_FEATURE_FLAG.wetness] = true;
  if (borderRoughness !== null) featureFlags[MAP_FEATURE_FLAG.borderRoughness] = true;
  if (surfaceWithWetGrid.surfaceLayerCount > 0) featureFlags[MAP_FEATURE_FLAG.surfaceLayers] = surfaceWithWetGrid.surfaceLayerCount;
  for (const layer of surface.layers) {
    if (layer.normalNode !== null) featureFlags[`SURFACE_NORMAL_${layer.index}`] = layer.normalUvSet;
    if (layer.sampleAo) featureFlags[`SURFACE_AO_${layer.index}`] = layer.occlusionUvSet;
  }
  if (tintMaskNode !== null) featureFlags[MAP_FEATURE_FLAG.tintMask] = true;
  if (glassBindings !== null) featureFlags[MAP_FEATURE_FLAG.glass] = true;
  if (parallaxBindings !== null) featureFlags[MAP_FEATURE_FLAG.parallax] = true;
  if (waterBindings !== null) {
    featureFlags[MAP_FEATURE_FLAG.water] = true;
    if (hasWaterOpaqueScene) featureFlags[MAP_FEATURE_FLAG.waterOpaqueScene] = true;
    if (waterBindings.kind === WATER_SHADER_KIND.flow) featureFlags[MAP_FEATURE_FLAG.waterFlow] = true;
    if (waterBindings.kind === WATER_SHADER_KIND.fancy && waterBindings.ssr !== null) featureFlags[MAP_FEATURE_FLAG.waterSsr] = true;
    if (waterBindings.kind === WATER_SHADER_KIND.fancy && waterBindings.debris !== null) featureFlags[MAP_FEATURE_FLAG.waterDebris] = true;
    if (waterBindings.kind === WATER_SHADER_KIND.fancy && waterBindings.foam !== null) featureFlags[MAP_FEATURE_FLAG.waterFoam] = true;
    if (waterBindings.kind === WATER_SHADER_KIND.fancy && waterBindings.caustics !== null) featureFlags[MAP_FEATURE_FLAG.waterCaustics] = true;
  }
  if (blend?.kind === MAP_BLEND_KIND.height) {
    featureFlags[MAP_FEATURE_FLAG.blendHeight] = true;
    featureFlags[MAP_FEATURE_FLAG.layers] = blend.layers.length;
  }
  if (blend?.kind === MAP_BLEND_KIND.mask) featureFlags[MAP_FEATURE_FLAG.blendMask] = true;
  if (blend?.kind === MAP_BLEND_KIND.decal) featureFlags[MAP_FEATURE_FLAG.decal] = true;
  if (pass.fog) featureFlags[MAP_FEATURE_FLAG.fog] = true;

  const meta: SurfaceMaterialMeta = {
    featureFlags,
    mapTexture: colour,
    tintMaskTexture,
    uvTransform,
    surface: surfaceWithWetGrid,
    wetness,
    borderRoughness,
    mipCoverage,
    water: waterBindings,
    waterOpaqueScene: hasWaterOpaqueScene ? pass.waterOpaqueScene : null,
    waterRefractionLimit,
    ownedTextures: [...ownedTexturesSet],
  };
  material.userData[MAP_MATERIAL_CONFIG.userDataKey] = meta;

  const programKey = `${JSON.stringify(featureFlags)}|${material.side}|${alpha}|${pass.clipping?.length ?? 0}`;

  let setTime: SurfaceMaterial['setTime'] = null;
  if (water !== null && waterBindings !== null) {
    setTime = (seconds) => {
      waterBindings.waterTime.value = seconds;
      if (waterBindings.kind === WATER_SHADER_KIND.fancy) {
        const offsets = waveOffsets(water, seconds);
        for (let i = 0; i < MAP_MATERIAL_CONFIG.waveOctaveCount; i += 1) {
          const pair = offsets[i] ?? [0, 0];
          waterBindings.waveOffsetData[i]!.set(pair[0], pair[1]);
        }
      }
    };
  } else if (moving) {
    const motion = { uvScale: [1, 1] as Pair, uvOffset: [0, 0] as Pair, scroll: base.scroll, animation: base.animation };
    setTime = (seconds) => {
      uvTransformVec.set(...baseUvTransform(batch.uvOrigin, batch.uvStep, base, size, seconds));
      surfaceMotionVec?.set(...baseUvTransform([0, 0], [1, 1], motion, size, seconds));
    };
  }
  setTime?.(0);

  return {
    material,
    setTime,
    featureFlags,
    needsPaint,
    needsSecondUv,
    needsColor,
    animatedFoliage,
    foliageVertexLighting,
    programKey,
  };
}
