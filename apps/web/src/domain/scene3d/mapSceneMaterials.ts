/** One material per batch: which defines its shader takes, and the uniforms behind them. */
import {
  AdditiveBlending, CustomBlending, type Data3DTexture, type DepthTexture, DoubleSide, DstColorFactor,
  FrontSide, MeshBasicMaterial, OneFactor, SrcColorFactor,
  Vector3, Vector4, ZeroFactor, type Vector2,
  type IUniform, type Plane, type Texture,
} from 'three';

import type { MapBatch, MapBlend, MapLayer, MapMaterial, MapScene, MapWater } from '../../data/mapSceneBinary';
import { MAP_ALPHA_TEST, MIP_COVERAGE_GLSL, foliageCoverageAvailable, mipCoverageUniforms } from './mapFoliageCoverage';
import { baseUvTransform, waveOctaves, waveOffsets, type Pair } from './mapSceneMath';
import {
  FRAGMENT_ALBEDO, FRAGMENT_COMPOSITES, FRAGMENT_OUTPUT, FRAGMENT_TINT, fragmentPars, VERTEX_PARS, VERTEX_PROJECT, VERTEX_UV,
} from './mapSceneShaders';
import { textureAnisotropy } from './mapSceneTextures';
import { PARALLAX_GLSL, bindSurfaceMaps, surfaceResponseShader } from './mapSurfaceResponse';
import { MAP_BORDER_ROUGHNESS_GLSL, MAP_WETNESS_GLSL, bindBorderRoughness, bindWetness, heightArrayLayers } from './mapWetness';

export type Uniforms = Record<string, IUniform>;

export interface WaterOpaqueSceneUniforms {
  readonly tOpaqueColor: IUniform<Texture | null>;
  readonly tOpaqueDepth: IUniform<DepthTexture | null>;
  readonly uScreenSize: IUniform<Vector2>;
  readonly uCameraNearFar: IUniform<Vector2>;
  readonly hasOpaqueScene: IUniform<boolean>;
}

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
  /** Sun, tonemap, lightmap and sky cube uniforms, shared by every material of the pass. */
  readonly uniforms: Uniforms;
  readonly reflective: boolean;
  readonly fog?: boolean;
  readonly fogOwnCube?: boolean;
  readonly placementOpacity?: IUniform<number>;
  /** Null for the 3D skybox: the cutaway does not cut the backdrop. */
  readonly clipping: Plane[] | null;
  readonly grid: { readonly origin: readonly [number, number, number]; readonly step: readonly [number, number, number] };
  /** World units per Source unit: one, but the sky camera's scale in the 3D skybox. */
  readonly worldScale: number;
  readonly sky: boolean;
  readonly waterOpaqueScene?: WaterOpaqueSceneUniforms;
  readonly waterBlueNoise?: IUniform<Texture | null>;
  readonly wetWeather?: MapScene['lighting']['wetWeather'];
  readonly packedWetWaves?: number;
  readonly foliageVolumes?: readonly Data3DTexture[];
}

export interface SurfaceMaterial {
  readonly material: MeshBasicMaterial;
  /** Present where the surface moves. */
  readonly setTime: ((seconds: number) => void) | null;
}

export const isBlended = ({ alpha }: MapMaterial): boolean => alpha !== 'opaque' && alpha !== 'cutout';

const IDENTITY_ROWS = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0];

/** Two vec3 rows per affine transform, four transforms. */
function affineUniforms(affines: readonly (readonly number[] | undefined)[], sets: readonly number[]): Uniforms {
  const rowU = new Float32Array(12);
  const rowV = new Float32Array(12);
  for (let index = 0; index < 4; index += 1) {
    const [a, b, tx, c, d, ty] = affines[index] ?? [1, 0, 0, 0, 1, 0];
    rowU.set([a!, b!, tx!], index * 3);
    rowV.set([c!, d!, ty!], index * 3);
  }
  return {
    layerRowU: { value: rowU },
    layerRowV: { value: rowV },
    // An array: Direct3D emulates a dynamic index into a vector, slowly.
    layerSet: { value: new Float32Array(Array.from({ length: 4 }, (_, index) => sets[index] ?? 1)) },
  };
}

function heightUniforms(
  blend: Extract<MapBlend, { kind: 'height' }>, pass: SurfacePass, packed: readonly number[],
  defines: Record<string, string | number>,
): Uniforms {
  const { layers, overlay } = blend;
  const perLayer = (values: (layer: (typeof layers)[number], index: number) => readonly number[]) =>
    new Float32Array(Array.from({ length: 3 }, (_, index) => layers[index] === undefined ? [0, 0, 0, 0] : values(layers[index], index)).flat());
  const rows = (matrix: (layer: (typeof layers)[number]) => readonly number[]) =>
    new Float32Array(Array.from({ length: 3 }, (_, index) => layers[index] === undefined ? IDENTITY_ROWS : matrix(layers[index])).flat());
  const facings = [layers[1]?.facing ?? null, layers[2]?.facing ?? null];
  const colorSamplers = new Map([[layers[0]!.texture, 'map']]);
  const heightSamplers = new Map<number, string>();
  const packedTextures = [...new Set(packed.map((index) => layers[index]!.height))];
  const samplers: Uniforms = {};
  if (packedTextures.length > 1) {
    defines['MAP_HEIGHT_ARRAY'] = '';
    samplers['layerHeightArray'] = { value: pass.heightArray!(packedTextures) };
  }
  for (const [index, layer] of layers.entries()) {
    const k = index + 1;
    if (index > 0) bind(layer.texture, `layerColor${k}`, `MAP_LAYER_COLOR_ALIAS_${k}`, colorSamplers, true);
    const slice = packedTextures.length > 1 ? packedTextures.indexOf(layer.height) : -1;
    if (slice !== -1) defines[`MAP_HEIGHT_SLICE_${k}`] = slice;
    else bind(layer.height, `layerHeight${k}`, `MAP_LAYER_HEIGHT_ALIAS_${k}`, heightSamplers, false);
  }

  function bind(texture: number, name: string, alias: string, bound: Map<number, string>, srgb: boolean) {
    const existing = bound.get(texture);
    if (existing !== undefined) {
      defines[alias] = existing;
    } else {
      bound.set(texture, name);
      samplers[name] = { value: pass.texture(texture, srgb) };
    }
  }

  return {
    ...affineUniforms(
      [layers[0]!.uv, layers[1]?.uv, layers[2]?.uv, overlay?.uv],
      [layers[0]!.uvSet, layers[1]?.uvSet ?? 1, layers[2]?.uvSet ?? 1, overlay?.uvSet ?? 1],
    ),
    ...samplers,
    ...(overlay === null ? {} : {
      overlayMap: { value: pass.texture(overlay.texture, true) },
      overlayLayerStrength: { value: overlay.layerStrength },
      overlayMaskStrength: { value: overlay.maskStrength },
      overlayContrast: { value: [overlay.darkness, overlay.brightness] },
    }),
    heightBand: { value: perLayer((layer) => [layer.heightScale, layer.heightZero, layer.softness, layer.maskWithHeight]) },
    heightResolution: { value: layers.flatMap(({ height }) => {
      const { width, height: rows } = pass.textures[height]!.mips[0]!;
      return [width, rows];
    }) },
    blendDistanceSoftness: { value: layers[0]!.distanceSoftness ?? 1 },
    layerMix: { value: perLayer((layer) => [layer.underlying, layer.colorOverlay, layer.colorReplace, layer.modelTint ? 1 : 0]) },
    layerMask: { value: perLayer((layer) => [layer.tintMask[0], layer.tintMask[1], layer.vertexColorMode, 0]) },
    correctRows: { value: rows((layer) => layer.correct ?? IDENTITY_ROWS) },
    tintedRows: { value: rows((layer) => layer.tinted) },
    // A direction without height gets a little, so that it can be normalised.
    facing: { value: new Float32Array(facings.flatMap((facing) => {
      if (facing === null) return [0, 0, 1, 0];
      const [x, y, z] = facing.direction;
      return [...new Vector3(x, y, z === 0 ? 0.0001 : z).normalize().toArray(), 1];
    })) },
    facingRange: { value: new Float32Array(facings.flatMap((facing) => [facing?.spread ?? 0, facing?.softness ?? 1])) },
    modelTintAmount: { value: blend.modelTintAmount },
    colorTint: { value: blend.colorTint },
  };
}

function bindLayerBorders(layers: readonly MapLayer[], defines: Record<string, string | number>): Uniforms {
  const colors = [layers[1]?.borderColor, layers[2]?.borderColor];
  if (!colors.some(Boolean)) return bindBorderRoughness(layers, defines);
  const shapes = layers.map((layer) => layer.borderRoughness != null || layer.borderColor === undefined ? layer : {
    ...layer, borderRoughness: { ...layer.borderColor, roughness: 0 },
  });
  defines['MAP_BORDER_COLOR'] = '';
  return {
    ...bindBorderRoughness(shapes, defines),
    borderColor: { value: colors.flatMap((color) => color === undefined ? [1, 1, 1, -1] : [...color.tint, color.mode]) },
    borderRoughnessEnabled: { value: [Number(layers[1]?.borderRoughness != null), Number(layers[2]?.borderRoughness != null)] },
  };
}

function maskUniforms(blend: Extract<MapBlend, { kind: 'mask' }>, pass: SurfacePass): Uniforms {
  const { mask } = blend;
  return {
    ...affineUniforms([blend.layer1Uv, blend.layer2Uv, mask?.uv], []),
    layerColor2: { value: pass.texture(blend.layer2, true) },
    tint1: { value: blend.tint1 },
    tint2: { value: blend.tint2 },
    ...(mask === null ? {} : {
      blendMask: { value: pass.texture(mask.texture, false) },
      maskChannel: { value: new Vector4(mask.channel === 'r' ? 1 : 0, mask.channel === 'g' ? 1 : 0, 0, mask.channel === 'a' ? 1 : 0) },
      maskSoftness: { value: mask.softness.source === 'constant' ? [mask.softness.value, 0, 0]
        : mask.softness.source === 'maskRed' ? [0, 1, 0] : [0, 0, 1] },
      border: { value: mask.border === null ? [0, 1, 0] : [mask.border.offset, mask.border.softness, mask.border.strength] },
      borderTint: { value: mask.border?.tint ?? [1, 1, 1] },
    }),
  };
}

function waterUniforms(water: MapWater, debris: boolean, pass: SurfacePass): Uniforms {
  const shared = {
    wavesMap: { value: pass.texture(water.waves, false) },
    waterTime: { value: 0 },
    waterColumn: { value: new Vector4(water.depth, water.maxDepth, water.fogStrength, water.decayStrength) },
    waterOptics: { value: [water.planeOffset / pass.worldScale, water.glossiness] },
    waterBody: { value: [water.fogShadowStrength, water.darkening, pass.worldScale] },
    fogColor: { value: water.fogColor },
    waterGlint: { value: new Vector4(water.reflectance, water.fresnelExponent, water.specularPower, water.debrisReflectance) },
  };
  const shader = water.shader;
  if (shader.kind === 'flow') return {
    ...shared,
    waterFlowMap: { value: pass.texture(shader.flowMap, false) },
    waterNoiseMap: { value: pass.texture(shader.noiseMap, false) },
    waterFlowScale: { value: [shader.worldPositionScale, shader.worldUvScale, shader.normalUvScale, shader.noiseUvScale] },
    waterFlowTiming: { value: [shader.timeScale, shader.phaseInterval, shader.scrollDistance, shader.lerpExponent] },
    waterFlowBump: { value: [shader.noiseStrength, shader.bumpStrength, shader.refractionAmount, shader.clipAdjustment] },
    waterFlowDepth: { value: [shader.depthStart, shader.depthEnd] },
    waterRefractionTint: { value: shader.refractionTint },
    waterFlowReflectionDirection: { value: shader.reflectionDirection },
    waterFlowReflection: { value: [...shader.reflectionColor, shader.reflectionPower] },
  };
  const ssr = shader.ssr;
  const [, , high] = water.frequencyWeights;
  const [rough, roughest] = water.roughness;
  return {
    ...shared,
    waveOctave: { value: new Float32Array(waveOctaves(water).flat()) },
    waveOffset: { value: new Float32Array(8) },
    waveIterations: { value: water.iterations },
    waveShape: { value: new Vector4(high, water.sharpness, water.phaseOffset, water.normalStrength) },
    waterBlueNoise: pass.waterBlueNoise ?? { value: pass.white },
    waterWaveOptics: { value: [shader.wavesHeightOffset, shader.reflectionDistanceEffect, shader.wavesNormalJitter, shader.edgeShapeEffect] },
    waterSurface: { value: [shader.edgeHardness, shader.debrisWobble, shader.cubeIntensity, shader.environmentBrightness] },
    waterSpecular: { value: [shader.specularNormalMultiple, shader.specularBloomThreshold, shader.specularBloomStrength, shader.debrisOilyness] },
    waterCubeRoughness: { value: shader.cubeRoughness },
    waterTriplanarCaustics: { value: shader.triplanarCaustics },
    ...(ssr === null ? {} : {
      waterSSRSteps: { value: ssr.steps },
      waterSSRTrace: { value: [ssr.stepSize, ssr.jitter, ssr.thickness, ssr.brightness] },
      waterSSRBoost: { value: [ssr.boostThreshold, ssr.boost] },
    }),
    // From far away, in the sky, water is at its roughest.
    waterRoughness: { value: [pass.sky ? roughest : rough, roughest] },
    decayColor: { value: water.decayColor },
    ...(!debris ? {} : {
      debrisMap: { value: pass.texture(water.debris!, true) },
      debrisShape: { value: new Vector4(water.debrisRange[0], water.debrisRange[1], water.debrisScale, water.debrisSharpness) },
      debrisTint: { value: water.debrisTint },
    }),
  };
}

export function createSurfaceMaterial(batch: MapBatch, pass: SurfacePass, gridDiagonal: number): SurfaceMaterial {
  const data = pass.materials[batch.material]!;
  const { alpha, blend, water, response } = data;
  const glass = response?.glass ?? null;
  const parallax = response?.parallax ?? null;
  const blended = isBlended(data);
  // Three draws every opaque mesh before the first transparent one, whatever
  // their renderOrder. All overlays go in the transparent list, so that one
  // renderOrder sequence layers blended and depth-writing decals alike.
  const solidOverlay = batch.overlay && !blended;

  // A mod2x texel is a factor around its 0.5 midpoint, not a colour.
  const colour = data.texture === null ? pass.white : pass.texture(data.texture, alpha !== 'mod2x');
  const material = new MeshBasicMaterial({
    map: colour,
    side: data.twoSided ? DoubleSide : FrontSide,
    clippingPlanes: pass.clipping,
    transparent: blended || batch.overlay,
    // Nothing to sort between the faces of a surface that writes depth.
    forceSinglePass: solidOverlay,
    depthWrite: !blended,
    opacity: blended ? data.opacity : 1,
    alphaTest: alpha === 'cutout' ? data.alphaCutoff : 0,
    polygonOffset: batch.overlay,
    polygonOffsetFactor: -1,
    polygonOffsetUnits: -4,
  });
  if (alpha === 'additive') material.blending = AdditiveBlending;
  if (alpha === 'cutout' && response?.effects?.foliage != null && pass.uniforms['mapDepthOnly']?.value !== true) {
    material.onBeforeRender = (renderer) => {
      const enabled = foliageCoverageAvailable(renderer);
      if (material.alphaToCoverage !== enabled) {
        material.alphaToCoverage = enabled;
        material.needsUpdate = true;
      }
    };
  }
  if (alpha === 'multiply' || alpha === 'mod2x' || solidOverlay) {
    material.blending = CustomBlending;
    // A depth-writing overlay replaces the colour although it is listed as transparent.
    material.blendSrc = solidOverlay ? OneFactor : DstColorFactor;
    material.blendDst = alpha === 'mod2x' ? SrcColorFactor : ZeroFactor;
    // The canvas has an alpha channel; changing it would show the page behind.
    material.blendSrcAlpha = ZeroFactor;
    material.blendDstAlpha = OneFactor;
  }

  const defines: Record<string, string | number> = {};
  if (pass.placementOpacity !== undefined) defines['MAP_PLACEMENT_FADE'] = '';
  const define = (name: string, value: string | number = '') => { defines[name] = value; };
  if (batch.normals != null) define('MAP_VERTEX_NORMAL');
  const sunColor: readonly number[] | undefined = pass.uniforms['sunColor']?.value;
  const receivesSun = sunColor === undefined || sunColor.some((channel) => channel !== 0);
  if (batch.lightmapUvs !== null) {
    define('MAP_LIGHT_LIGHTMAP');
  }
  // Blended surfaces and water take the lights only where the lightmap holds their shadow mask.
  // The flow water shader has no local-light term.
  if (!pass.sky && !data.unlit && water?.shader.kind !== 'flow'
    && (batch.lightmapUvs !== null || (water === null && !blended))
    && 'mapLocalLightData' in pass.uniforms) {
    define('MAP_BAKED_LOCAL_LIGHTS');
  }
  if (batch.light !== null) define('MAP_LIGHT_VERTEX');
  if (receivesSun && water === null && !blended && 'smokeShadowCount' in pass.uniforms &&
    (batch.lightmapUvs !== null || batch.light !== null)) define('MAP_SMOKE_SHADOWS');
  if (batch.lightmapUvs !== null || batch.light !== null) {
    if (receivesSun && !blended && 'playerSunShadowEnabled' in pass.uniforms) define('MAP_PLAYER_SHADOWS');
    if ('uDynamicPointCount' in pass.uniforms) define('MAP_DYNAMIC_LIGHTS');
  }
  if (alpha === 'multiply' || alpha === 'mod2x') define('MAP_MODULATE', alpha === 'mod2x' ? '0.5' : '1.0');
  if (alpha === 'additive' && pass.fog) define('MAP_ADDITIVE');
  if (alpha === 'cutout') {
    if ((data.alphaCutoffs?.length ?? 0) > 1) define('MAP_ALPHA_MIPS', data.alphaCutoffs!.length);
  }
  if (glass !== null) define('MAP_GLASS');
  if (parallax !== null) define('MAP_PARALLAX');
  if (data.tintMask !== null) define('MAP_TINT_MASK');
  if (blended) define('MAP_TINT_COVERAGE');
  const metal = response !== undefined && (response.metalness > 0 || response.metalnessTexture);
  if (metal && blend === null && water === null && glass === null && alpha === 'opaque') {
    define('MAP_METALNESS');
    if (response.metalnessTexture) define('MAP_METALNESS_TEXTURE');
  }
  if (pass.fog) {
    define('MAP_FOG');
    if (pass.fogOwnCube) define('MAP_FOG_OWN_CUBE');
  }
  const debris = water !== null && water.debris !== null && !pass.sky;
  const skyboxFade = pass.waterBlueNoise === undefined ? undefined : water?.skyboxFade;
  if (blend?.kind === 'height') {
    define('MAP_BLEND_HEIGHT');
    define('MAP_LAYERS', blend.layers.length);
    if (blend.newBlending) define('MAP_NEW_BLENDING');
    if (blend.overlay !== null) define('MAP_OVERLAY');
  }
  if (blend?.kind === 'mask') {
    define('MAP_BLEND_MASK');
    if (blend.mask !== null) define('MAP_MASK_TEXTURE');
  }
  if (blend?.kind === 'height' || blend?.kind === 'mask') define('MAP_LAYER_UVS');
  const twoTexture = data.twoTexture;
  if (twoTexture !== undefined) {
    define('MAP_LAYER_UVS');
    define('MAP_TWO_TEXTURE');
  }
  if (blend?.kind === 'decal') define('MAP_DECAL');
  if (blend?.kind === 'decal' || (blend?.kind === 'height' &&
    (blend.layers.some(({ uvSet }) => uvSet === 2) || blend.overlay?.uvSet === 2))) define('MAP_SECOND_UV');
  if (water !== null) {
    define('MAP_WATER');
    if (pass.waterOpaqueScene !== undefined) define('MAP_WATER_OPAQUE_SCENE');
    if (pass.sky) define('MAP_WATER_SKY_COPY');
    if (water.shader.kind === 'flow') define('MAP_WATER_FLOW');
    if (water.shader.kind === 'fancy' && water.shader.ssr !== null) define('MAP_WATER_SSR');
    if (debris) define('MAP_WATER_DEBRIS');
    if (skyboxFade !== undefined) define('MAP_WATER_SKYBOX_FADE');
  }
  if (water !== null || blend?.kind === 'height' || blend?.kind === 'mask') define('MAP_PAINT');

  // Layer blends transform the raw coordinates themselves.
  const layered = blend?.kind === 'height' || blend?.kind === 'mask';
  const base = layered || twoTexture !== undefined
    ? { uvScale: [1, 1] as Pair, uvOffset: [0, 0] as Pair, scroll: data.scroll, animation: null } : data;
  const top = data.texture === null ? undefined : pass.textures[data.texture]!.mips[0]!;
  const size: Pair = [top?.width ?? 1, top?.height ?? 1];
  const uvTransform = new Vector4(...baseUvTransform(batch.uvOrigin, batch.uvStep, base, size, 0));
  const volumes = pass.foliageVolumes;
  const surfaceUniforms = bindSurfaceMaps(data, batch, pass.texture, pass.whiteOcclusion, defines,
    volumes === undefined ? undefined : (index) => volumes[index]!);
  const wetUniforms = bindWetness(data.wetness, pass.wetWeather, pass.texture, defines, surfaceUniforms);
  const borderUniforms = blend?.kind === 'height' ? bindLayerBorders(blend.layers, defines) : {};
  const wet = 'MAP_WETNESS' in defines;
  if (wet && !('MAP_SURFACE_LAYERS' in defines)) {
    define('MAP_SURFACE_LAYERS', 1);
    surfaceUniforms['surfaceUvGrid'] = { value: new Vector4(...batch.uvStep, ...batch.uvOrigin) };
  }
  const hasNormal = Object.keys(defines).some((name) => name.startsWith('SURFACE_NORMAL_') || name.startsWith('DETAIL_NORMAL_'));
  const foliage = 'MAP_FOLIAGE_SURFACE' in defines;
  const transmissive = 'MAP_TRANSMISSIVE' in defines;
  if (data.twoSided && data.dontFlipBackfaceNormals === true) {
    define('MAP_KEEP_BACKFACE_NORMAL');
  }
  // Vertex light is baked along the front normal, so a two-sided back face (or transmissive back side) samples the probes.
  if ((foliage || transmissive || (data.twoSided && data.dontFlipBackfaceNormals !== true))
    && batch.lightmapUvs === null && batch.light !== null
    && 'actorProbeBoxCount' in pass.uniforms) {
    define('MAP_PIXEL_PROBES');
  }
  // Water and the tangent-frame shaders also use the original view-space varying.
  if (!hasNormal && !wet && parallax === null && water === null) define('MAP_WORLD_VIEW');
  if (alpha === 'cutout' && hasNormal) {
    define('MAP_SPECULAR_AA');
  }
  if (data.alphaEdgeStrength !== undefined) define('MAP_AUTHORED_ALPHA_EDGE');
  if (!foliage && batch.lightmapUvs !== null && 'directionalMap' in pass.uniforms && hasNormal) {
    define('MAP_DIRECTIONAL_LIGHTMAP');
  }
  const layeredReflection = blend?.kind === 'height' && (blend.layers.length === 1 || wet
    || blend.layers.some(({ borderRoughness }) => borderRoughness != null));
  const packedHeights = layeredReflection && pass.heightArray !== undefined ? heightArrayLayers(blend.layers, pass.textures) : [];
  // Layered terrain can fill WebGL2's 16 fragment texture units unless height/BRDF maps are packed.
  if (pass.reflective && (water !== null || glass !== null || !pass.sky && !batch.overlay
    && (alpha === 'opaque' || (foliage || wet) && alpha === 'cutout') && (blend === null || layeredReflection)
    && ('MAP_METALNESS' in defines || hasNormal || wet))) {
    define('MAP_LOCAL_REFLECTION');
    if (!foliage && water === null && glass === null && 'mapBrdf' in pass.uniforms) {
      define('MAP_ENVIRONMENT_BRDF');
      if (layeredReflection && 'mapIblBrdfStart' in pass.uniforms) define('MAP_ENVIRONMENT_BRDF_PACKED');
    }
    if (layeredReflection && wet && data.wetness?.waves === pass.packedWetWaves) {
      define('MAP_WET_WAVES_PACKED');
      delete wetUniforms['wetWaves'];
    }
  }
  const moving = base.animation !== null || base.scroll[0] !== 0 || base.scroll[1] !== 0;
  const surfaceMotion = moving && !layered && 'MAP_SURFACE_LAYERS' in defines ? new Vector4() : null;
  if (surfaceMotion !== null) define('MAP_SURFACE_MOTION');
  const uniforms: Uniforms = {
    ...pass.uniforms,
    ...surfaceUniforms,
    ...wetUniforms,
    ...borderUniforms,
    mapReflectance: { value: response?.reflectance ?? 0.04 },
    ...(glass === null ? {} : {
      mapGlassTint: { value: glass.tint === null ? pass.white : pass.texture(glass.tint, true) },
      mapGlassOpacity: { value: glass.opacityRange },
      mapGlassRoughness: { value: glass.roughness },
    }),
    ...(parallax === null ? {} : {
      mapParallaxMaskTexture: { value: pass.texture(parallax.mask, false) },
      mapParallaxLayer1: { value: pass.texture(parallax.layers[0].color, true) },
      mapParallaxLayer2: { value: pass.texture(parallax.layers[1].color, true) },
      mapParallaxShape: { value: new Float32Array(parallax.layers.flatMap((layer) => [layer.offset, layer.refraction, ...layer.blur])) },
      mapParallaxTint: { value: new Float32Array(parallax.layers.flatMap((layer) => [...layer.emissive])) },
      mapParallaxFresnel: { value: parallax.emissiveFresnel },
    }),
    ...('MAP_METALNESS' in defines ? { mapMetalness: { value: response!.metalness } } : {}),
    ...('MAP_ALPHA_MIPS' in defines ? mipCoverageUniforms(colour, data.alphaCutoffs!) : {}),
    ...(data.alphaEdgeStrength === undefined ? {} : { mapAlphaEdgeStrength: { value: data.alphaEdgeStrength } }),
    ...(twoTexture === undefined ? {} : {
      ...affineUniforms([twoTexture.primaryUv, twoTexture.secondaryUv], [1, 1]),
      mapSecondTexture: { value: pass.texture(twoTexture.texture, true) },
      mapPrimaryUvRate: { value: twoTexture.offsetRate ?? [0, 0] },
    }),
    ...(surfaceMotion === null ? {} : { surfaceMotion: { value: surfaceMotion } }),
    ...(blend?.kind === 'height' || wet || 'MAP_SURFACE_PROJECTED' in defines ? {
      gridOrigin: { value: pass.grid.origin }, gridStep: { value: pass.grid.step },
    } : {}),
    uvTransform: { value: uvTransform },
    // Not the default (0, 0, 0, 1), whose last part would move an absent set to (0, 1).
    uv2Transform: { value: batch.uvs2 === null ? new Vector4(0, 0, 0, 0) : new Vector4(...batch.uvs2.step, ...batch.uvs2.origin) },
    ...(data.tintMask === null ? {} : { tintMask: { value: pass.texture(data.tintMask, false) } }),
    // An overlay lies on its surface, but the two are snapped to the position
    // grid separately and can end up a grid diagonal apart: more than polygon
    // offset covers face-on. Blended overlays also clear the depth-writing ones.
    depthLift: { value: batch.overlay ? gridDiagonal * (blended ? 2 : 1) : 0 },
    ...(blend?.kind === 'height' ? heightUniforms(blend, pass, packedHeights, defines) : {}),
    ...(blend?.kind === 'mask' ? maskUniforms(blend, pass) : {}),
    ...(blend?.kind === 'decal' ? {
      decalMap: { value: pass.texture(blend.texture, true) },
      decalMultiply: { value: blend.multiply ? 1 : 0 },
    } : {}),
    ...(water === null ? {} : {
      ...waterUniforms(water, debris, pass),
      ...(skyboxFade === undefined ? {} : {
        waterFadeBounds: { value: new Vector4(...skyboxFade.min,
          1 / (skyboxFade.max[0] - skyboxFade.min[0]), 1 / (skyboxFade.max[1] - skyboxFade.min[1])) },
        waterFadeRange: { value: skyboxFade.range },
      }),
      ...pass.waterOpaqueScene,
      waterRefractionLimit: { value: response?.waterRefractionLimit ?? 0.1 },
    }),
  };

  material.defines = defines;
  material.onBeforeCompile = (shader, renderer) => {
    const anisotropy = uniforms['mapAlphaAnisotropy'];
    if (anisotropy !== undefined && renderer !== null) {
      anisotropy.value = textureAnisotropy(colour, renderer);
    }
    Object.assign(shader.uniforms, uniforms);
    if (pass.placementOpacity !== undefined) shader.uniforms['mapPlacementOpacity'] = pass.placementOpacity;
    shader.vertexShader = VERTEX_PARS + shader.vertexShader
      .replace('#include <uv_vertex>', VERTEX_UV)
      .replace('#include <project_vertex>', VERTEX_PROJECT);
    shader.fragmentShader = `uniform bool mapDepthOnly;\n${pass.placementOpacity === undefined ? '' : 'uniform float mapPlacementOpacity;\n'}${fragmentPars(defines)}` + shader.fragmentShader
      .replace('#include <clipping_planes_pars_fragment>',
        MAP_WETNESS_GLSL + MAP_BORDER_ROUGHNESS_GLSL + FRAGMENT_COMPOSITES
        + surfaceResponseShader(defines) + PARALLAX_GLSL + MIP_COVERAGE_GLSL)
      .replace('#include <map_fragment>', `
${pass.placementOpacity === undefined ? '' : `
  if (mapPlacementOpacity < 1.0) {
    float threshold = fract(52.9829189 * fract(dot(floor(gl_FragCoord.xy), vec2(0.06711056, 0.00583715))));
    if (mapPlacementOpacity <= threshold) discard;
  }`}
#ifndef USE_ALPHATEST
  if (mapDepthOnly) { gl_FragColor = vec4(0.0); return; }
#endif
${FRAGMENT_ALBEDO}`)
      .replace('#include <alphatest_fragment>', MAP_ALPHA_TEST)
      .replace('#include <color_fragment>', FRAGMENT_TINT)
      .replace('#include <opaque_fragment>', `${FRAGMENT_OUTPUT}
#if defined(USE_ALPHATEST) && defined(ALPHA_TO_COVERAGE)
  gl_FragColor.a = mapSampleCoverage;
#endif`);
    // Both factors scale light, but the canvas multiplies encoded values, so the
    // factor is encoded on output. The mod2x texel is the factor itself (it is
    // not sRGB decoded); the blend doubles it, which is undone after encoding.
    if (alpha === 'mod2x') {
      shader.fragmentShader = shader.fragmentShader.replace('#include <colorspace_fragment>',
        'gl_FragColor.rgb *= 2.0;\n#include <colorspace_fragment>\ngl_FragColor.rgb *= 0.5;');
    }
  };
  // One source; the defines, which Three keys programs by, select the variant.
  // Without a stable key Three would identify programs by the closure's text.
  material.customProgramCacheKey = () => 'map-scene';

  let setTime: SurfaceMaterial['setTime'] = null;
  if (water !== null) {
    const clock = uniforms['waterTime']!;
    const offsets = uniforms['waveOffset']?.value as Float32Array | undefined;
    setTime = (seconds) => {
      clock.value = seconds;
      offsets?.set(waveOffsets(water, seconds).flat());
    };
  } else if (moving) {
    const motion = { uvScale: [1, 1] as Pair, uvOffset: [0, 0] as Pair, scroll: base.scroll, animation: base.animation };
    setTime = (seconds) => {
      uvTransform.set(...baseUvTransform(batch.uvOrigin, batch.uvStep, base, size, seconds));
      surfaceMotion?.set(...baseUvTransform([0, 0], [1, 1], motion, size, seconds));
    };
  }
  setTime?.(0);
  return { material, setTime };
}
