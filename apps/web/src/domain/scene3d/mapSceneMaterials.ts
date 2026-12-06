/** One WebGPU NodeMaterial per batch: builds its composable TSL graph and typed uniform nodes. */
import {
  AdditiveBlending, CustomBlending, type Data3DTexture, DoubleSide, DstColorFactor,
  FrontSide, OneFactor, SrcColorFactor, Vector2, Vector3, Vector4, ZeroFactor,
  type Plane, type Texture,
} from 'three';
import { texture, uniform, uniformArray } from 'three/tsl';
import {
  MeshBasicNodeMaterial, type TextureNode, type UniformNode, type WebGPURenderer,
} from 'three/webgpu';

import type { MapBatch, MapBlend, MapLayer, MapMaterial, MapScene, MapWater } from '../../data/mapSceneBinary';
import { foliageCoverageAvailable, mipCoverageUniforms, type MipCoverageUniforms } from './mapFoliageCoverage';
import { baseUvTransform, waveOctaves, waveOffsets, type Pair } from './mapSceneMath';
import {
  tslBuildMapSurfaceMaterialNodes,
  type DecalBlendBindings, type GlassBindings, type HeightBlendBindings, type MapShadowHooks,
  type MapSharedPassUniforms, type MapSurfaceShaderConfig, type MaskBlendBindings,
  type TwoTextureBindings,
} from './mapSceneShaders';
import { textureAnisotropy } from './mapSceneTextures';
import {
  bindSurfaceMaps, type MapParallaxUniforms, type SurfaceResponseBindings,
} from './mapSurfaceResponse';
import {
  type WaterOpaqueSceneUniforms, type WaterShaderUniforms,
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

export const isBlended = ({ alpha }: MapMaterial): boolean => alpha !== 'opaque' && alpha !== 'cutout';

const IDENTITY_ROWS = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0] as const;

function makeAffineRows(affines: readonly (readonly number[] | undefined)[], count: 2 | 3 | 4) {
  const rowU: UniformNode<'vec3', Vector3>[] = [];
  const rowV: UniformNode<'vec3', Vector3>[] = [];
  for (let i = 0; i < count; i += 1) {
    const [a, b, tx, c, d, ty] = affines[i] ?? [1, 0, 0, 0, 1, 0];
    rowU.push(uniform(new Vector3(a, b, tx)));
    rowV.push(uniform(new Vector3(c, d, ty)));
  }
  return { rowU, rowV };
}

function buildHeightBlend(
  blend: Extract<MapBlend, { kind: 'height' }>,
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

  const { rowU, rowV } = makeAffineRows(
    [layers[0]!.uv, layers[1]?.uv, layers[2]?.uv, overlay?.uv],
    4,
  );
  const layerSet: readonly [number, number, number, number] = [
    layers[0]!.uvSet,
    layers[1]?.uvSet ?? 1,
    layers[2]?.uvSet ?? 1,
    overlay?.uvSet ?? 1,
  ];

  const makePerLayerVec4 = (fn: (l: MapLayer) => readonly [number, number, number, number]) =>
    [0, 1, 2].map((i) => {
      const layer = layers[i];
      return uniform(new Vector4(...(layer ? fn(layer) : [0, 0, 0, 0])));
    }) as [
      UniformNode<'vec4', Vector4>, UniformNode<'vec4', Vector4>, UniformNode<'vec4', Vector4>,
    ];

  const makeMatrixRows = (get: (l: MapLayer) => readonly number[]) => {
    const out: UniformNode<'vec4', Vector4>[] = [];
    for (let i = 0; i < 3; i += 1) {
      const layer = layers[i];
      const m = layer ? get(layer) : IDENTITY_ROWS;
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

  const facings = [layers[1]?.facing ?? null, layers[2]?.facing ?? null] as const;
  const facingNodes = facings.map((f) => {
    if (f === null) return uniform(new Vector4(0, 0, 1, 0));
    const [x, y, z] = f.direction;
    const n = new Vector3(x, y, z === 0 ? 0.0001 : z).normalize();
    return uniform(new Vector4(n.x, n.y, n.z, 1));
  }) as [UniformNode<'vec4', Vector4>, UniformNode<'vec4', Vector4>];
  const facingRange = facings.map((f) => uniform(new Vector2(f?.spread ?? 0, f?.softness ?? 1))) as [
    UniformNode<'vec2', Vector2>, UniformNode<'vec2', Vector2>,
  ];

  // Bind layer borders (color + roughness)
  const borderColors = [layers[1]?.borderColor, layers[2]?.borderColor] as const;
  const hasBorderColor = borderColors.some(Boolean);
  const borderLayers = hasBorderColor
    ? layers.map((layer) => layer.borderRoughness != null || layer.borderColor === undefined
      ? layer
      : { ...layer, borderRoughness: { ...layer.borderColor, roughness: 0 } })
    : layers;
  const borderRoughness = bindBorderRoughness(borderLayers);

  const borderColorNodes = hasBorderColor
    ? [
      uniform(new Vector4(...(borderColors[0] ? [...borderColors[0].tint, borderColors[0].mode] : [1, 1, 1, -1]))),
      uniform(new Vector4(...(borderColors[1] ? [...borderColors[1].tint, borderColors[1].mode] : [1, 1, 1, -1]))),
    ] as const
    : null;
  const borderRoughnessEnabled = hasBorderColor
    ? uniform(new Vector2(Number(layers[1]?.borderRoughness != null), Number(layers[2]?.borderRoughness != null)))
    : null;

  const bindings: HeightBlendBindings = {
    kind: 'height',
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
    layerRowU: rowU as [UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>],
    layerRowV: rowV as [UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>],
    layerSet,
    heightBand: makePerLayerVec4((l) => [l.heightScale, l.heightZero, l.softness, l.maskWithHeight]),
    heightResolution: [makeRes(0), makeRes(1), makeRes(2)],
    blendDistanceSoftness: uniform(layers[0]!.distanceSoftness ?? 1),
    layerMix: makePerLayerVec4((l) => [l.underlying, l.colorOverlay, l.colorReplace, l.modelTint ? 1 : 0]),
    layerMask: makePerLayerVec4((l) => [l.tintMask[0], l.tintMask[1], l.vertexColorMode, 0]),
    correctRows: makeMatrixRows((l) => l.correct ?? IDENTITY_ROWS),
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
  blend: Extract<MapBlend, { kind: 'mask' }>,
  pass: SurfacePass,
  trackTex: (tex: Texture) => TextureNode,
): MaskBlendBindings {
  const { mask } = blend;
  const { rowU, rowV } = makeAffineRows([blend.layer1Uv, blend.layer2Uv, mask?.uv], 3);
  return {
    kind: 'mask',
    layerColor2: trackTex(pass.texture(blend.layer2, true)),
    tint1: uniform(new Vector3(...blend.tint1)),
    tint2: uniform(new Vector3(...blend.tint2)),
    layerRowU: rowU as [UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>],
    layerRowV: rowV as [UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>],
    mask: mask === null ? null : {
      blendMask: trackTex(pass.texture(mask.texture, false)),
      maskChannel: uniform(new Vector4(
        mask.channel === 'r' ? 1 : 0,
        mask.channel === 'g' ? 1 : 0,
        0,
        mask.channel === 'a' ? 1 : 0,
      )),
      maskSoftness: uniform(new Vector3(
        mask.softness.source === 'constant' ? mask.softness.value : 0,
        mask.softness.source === 'maskRed' ? 1 : 0,
        mask.softness.source === 'paintAlpha' ? 1 : 0,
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
  if (shader.kind === 'flow') {
    return {
      ...shared,
      kind: 'flow',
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
    kind: 'fancy',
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
  const colour = data.texture === null ? pass.white : pass.texture(data.texture, alpha !== 'mod2x');
  const mapTexNode = trackTex(colour);

  const material = new MeshBasicNodeMaterial({
    side: data.twoSided ? DoubleSide : FrontSide,
    transparent: blended || batch.overlay,
    forceSinglePass: solidOverlay,
    depthWrite: !blended,
    opacity: blended ? data.opacity : 1,
    alphaTest: alpha === 'cutout' ? data.alphaCutoff : 0,
    polygonOffset: batch.overlay,
    polygonOffsetFactor: -1,
    polygonOffsetUnits: -4,
    toneMapped: false,
  });
  if (pass.clipping !== null) material.clippingPlanes = pass.clipping;
  if (alpha === 'additive') material.blending = AdditiveBlending;
  if (alpha === 'multiply' || alpha === 'mod2x' || solidOverlay) {
    material.blending = CustomBlending;
    material.blendSrc = solidOverlay ? OneFactor : DstColorFactor;
    material.blendDst = alpha === 'mod2x' ? SrcColorFactor : ZeroFactor;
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

  const layeredReflection = blend?.kind === 'height' && (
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
  const specularAA = alpha === 'cutout' && hasNormal;

  const hasLocalReflection =
    pass.reflective && (
      water !== null
      || glass !== null
      || (
        !pass.sky
        && !batch.overlay
        && (alpha === 'opaque' || ((foliage || wet) && alpha === 'cutout'))
        && (blend === null || layeredReflection)
        && ((response !== undefined && (response.metalness > 0 || response.metalnessTexture)) || hasNormal || wet)
      )
    );
  const useEnvironmentBrdf = hasLocalReflection && !foliage && water === null && glass === null && shared.mapBrdf !== null;
  const packEnvironmentBrdf = useEnvironmentBrdf && layeredReflection && shared.mapIblBrdfStart !== null;
  const packWetWaves = hasLocalReflection && canPackWetWaves && wet && shared.wetWavesRegion !== null;

  const receivesLocalLights = !pass.sky
    && !data.unlit
    && water?.shader.kind !== 'flow'
    && (batch.lightmapUvs !== null || (water === null && !blended))
    && shared.localLights !== null;

  const metal = response !== undefined && (response.metalness > 0 || response.metalnessTexture)
    && blend === null && water === null && glass === null && alpha === 'opaque';

  const layered = blend?.kind === 'height' || blend?.kind === 'mask';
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
  if (blend?.kind === 'height') {
    const built = buildHeightBlend(blend, pass, packedHeights, mapTexNode, trackTex);
    blendBindings = built.bindings;
    borderRoughness = built.borderRoughness;
  } else if (blend?.kind === 'mask') {
    blendBindings = buildMaskBlend(blend, pass, trackTex);
  } else if (blend?.kind === 'decal') {
    blendBindings = {
      kind: 'decal',
      decalMap: trackTex(pass.texture(blend.texture, true)),
      decalMultiply: uniform(blend.multiply ? 1 : 0),
    };
  }

  let twoTextureBindings: TwoTextureBindings | null = null;
  if (twoTextureData !== undefined) {
    const { rowU, rowV } = makeAffineRows([twoTextureData.primaryUv, twoTextureData.secondaryUv], 2);
    twoTextureBindings = {
      layerRowU: rowU as [UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>],
      layerRowV: rowV as [UniformNode<'vec3', Vector3>, UniformNode<'vec3', Vector3>],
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

  const waterRefractionLimit = water === null ? null : uniform(response?.waterRefractionLimit ?? 0.1);
  const waterBindings = water === null
    ? null
    : buildWaterUniforms(water, debris, pass, surface, waterRefractionLimit!, skyboxFade, trackTex);

  const mipCoverage = alpha === 'cutout' && (data.alphaCutoffs?.length ?? 0) > 1
    ? mipCoverageUniforms(colour, data.alphaCutoffs!)
    : null;
  const alphaEdgeStrength = data.alphaEdgeStrength === undefined ? null : uniform(data.alphaEdgeStrength);

  const needsPaint = water !== null || blend?.kind === 'height' || blend?.kind === 'mask' || wet;
  const needsSecondUv = surface.needsSecondUv
    || blend?.kind === 'decal'
    || (blend?.kind === 'height' && (blend.layers.some(({ uvSet }) => uvSet === 2) || blend.overlay?.uvSet === 2));
  const animatedFoliage = surface.foliageWind !== null;
  const foliageVertexLighting = surface.foliageShading.vertexLighting !== null;
  const needsColor = blend?.kind === 'height' || animatedFoliage || foliageVertexLighting;
  const needsGrid = blend?.kind === 'height' || wet || surface.needsProjected;

  const surfaceWithWetGrid: SurfaceResponseBindings = wet && surface.surfaceUvGrid === null
    ? {
      ...surface,
      surfaceLayerCount: Math.max(surface.surfaceLayerCount, 1),
      surfaceUvGrid: uniform(new Vector4(batch.uvStep[0], batch.uvStep[1], batch.uvOrigin[0], batch.uvOrigin[1])),
    }
    : surface;

  const wantsAlphaToCoverage = alpha === 'cutout' && foliage && !shared.mapDepthOnly.value;

  const buildNodes = (alphaToCoverage: boolean) => {
    const shaderConfig: MapSurfaceShaderConfig = {
      shared,
      mapTex: mapTexNode,
      alpha,
      alphaTest: uniform(alpha === 'cutout' ? data.alphaCutoff : 0),
      opacity: uniform(blended ? data.opacity : 1),
      alphaToCoverage,
      mipCoverage,
      alphaEdgeStrength,
      uvTransform,
      uv2Transform,
      depthLift: uniform(batch.overlay ? gridDiagonal * (blended ? 2 : 1) : 0),
      mapReflectance: uniform(response?.reflectance ?? 0.04),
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
      const gpuRenderer = renderer as unknown as WebGPURenderer | null;
      if (mipCoverage !== null && gpuRenderer !== null && typeof gpuRenderer.getMaxAnisotropy === 'function') {
        mipCoverage.mapAlphaAnisotropy.value = textureAnisotropy(colour, gpuRenderer);
      }
      if (wantsAlphaToCoverage && gpuRenderer !== null && typeof gpuRenderer.getRenderTarget === 'function') {
        const enabled = foliageCoverageAvailable(gpuRenderer);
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
  if (batch.normals != null) featureFlags['MAP_VERTEX_NORMAL'] = true;
  if (batch.lightmapUvs !== null) featureFlags['MAP_LIGHT_LIGHTMAP'] = true;
  if (batch.light !== null) featureFlags['MAP_LIGHT_VERTEX'] = true;
  if (receivesLocalLights) featureFlags['MAP_BAKED_LOCAL_LIGHTS'] = true;
  if (hasPixelProbes) featureFlags['MAP_PIXEL_PROBES'] = true;
  if (keepBackfaceNormal) featureFlags['MAP_KEEP_BACKFACE_NORMAL'] = true;
  if (foliage) featureFlags['MAP_FOLIAGE_SURFACE'] = true;
  if (transmissive) featureFlags['MAP_TRANSMISSIVE'] = true;
  if (surface.foliageShading.transmissive?.disableShadows) featureFlags['MAP_BAKED_TRANSMISSIVE_SHADOWS'] = true;
  if (surface.foliageShading.transmissive?.useAlbedo) featureFlags['MAP_TRANSMISSIVE_ALBEDO'] = true;
  if (animatedFoliage) featureFlags['MAP_FOLIAGE_WIND'] = true;
  if (foliageVertexLighting) featureFlags['MAP_FOLIAGE_VERTEX_LIGHTING'] = true;
  if (hasDirectionalLightmap) featureFlags['MAP_DIRECTIONAL_LIGHTMAP'] = true;
  if (hasLocalReflection) featureFlags['MAP_LOCAL_REFLECTION'] = true;
  if (useEnvironmentBrdf) featureFlags['MAP_ENVIRONMENT_BRDF'] = true;
  if (wet) featureFlags['MAP_WETNESS'] = true;
  if (borderRoughness !== null) featureFlags['MAP_BORDER_ROUGHNESS'] = true;
  if (surfaceWithWetGrid.surfaceLayerCount > 0) featureFlags['MAP_SURFACE_LAYERS'] = surfaceWithWetGrid.surfaceLayerCount;
  for (const layer of surface.layers) {
    if (layer.normalNode !== null) featureFlags[`SURFACE_NORMAL_${layer.index}`] = layer.normalUvSet;
    if (layer.sampleAo) featureFlags[`SURFACE_AO_${layer.index}`] = layer.occlusionUvSet;
  }
  if (tintMaskNode !== null) featureFlags['MAP_TINT_MASK'] = true;
  if (glassBindings !== null) featureFlags['MAP_GLASS'] = true;
  if (parallaxBindings !== null) featureFlags['MAP_PARALLAX'] = true;
  if (waterBindings !== null) {
    featureFlags['MAP_WATER'] = true;
    if (hasWaterOpaqueScene) featureFlags['MAP_WATER_OPAQUE_SCENE'] = true;
    if (waterBindings.kind === 'flow') featureFlags['MAP_WATER_FLOW'] = true;
    if (waterBindings.kind === 'fancy' && waterBindings.ssr !== null) featureFlags['MAP_WATER_SSR'] = true;
    if (waterBindings.kind === 'fancy' && waterBindings.debris !== null) featureFlags['MAP_WATER_DEBRIS'] = true;
    if (waterBindings.kind === 'fancy' && waterBindings.foam !== null) featureFlags['MAP_WATER_FOAM'] = true;
    if (waterBindings.kind === 'fancy' && waterBindings.caustics !== null) featureFlags['MAP_WATER_CAUSTICS'] = true;
  }
  if (blend?.kind === 'height') {
    featureFlags['MAP_BLEND_HEIGHT'] = true;
    featureFlags['MAP_LAYERS'] = blend.layers.length;
  }
  if (blend?.kind === 'mask') featureFlags['MAP_BLEND_MASK'] = true;
  if (blend?.kind === 'decal') featureFlags['MAP_DECAL'] = true;
  if (pass.fog) featureFlags['MAP_FOG'] = true;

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
  material.userData['surfaceMeta'] = meta;

  const programKey = `${JSON.stringify(featureFlags)}|${material.side}|${alpha}|${pass.clipping?.length ?? 0}`;

  let setTime: SurfaceMaterial['setTime'] = null;
  if (water !== null && waterBindings !== null) {
    setTime = (seconds) => {
      waterBindings.waterTime.value = seconds;
      if (waterBindings.kind === 'fancy') {
        const offsets = waveOffsets(water, seconds);
        for (let i = 0; i < 4; i += 1) {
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
