import { RedFormat, Vector4, type Data3DTexture, type Texture } from 'three';

import type { MapBatch, MapMaterial } from '../../data/mapSceneBinary';
import type { Uniforms } from './mapSceneMaterials';
import { bindFoliageShading, FOLIAGE_NORMAL_GLSL, FOLIAGE_REFLECTION_GLSL } from './mapFoliageShading';
import { SURFACE_LIGHTING } from './surfaceLighting';

type Defines = Record<string, string | number>;
function bindMaterialEffects(
  material: MapMaterial, batch: MapBatch, texture: (index: number, srgb: boolean) => Texture,
  defines: Defines, uniforms: Uniforms, windVolume?: (index: number) => Data3DTexture,
): void {
  const effects = material.response?.effects;
  if (effects === undefined) return;
  if (material.water !== null) {
    const water = effects.waterFoamCaustics;
    if (water == null) return;
    if (water.foamTexture !== null && water.foamDepth > 0 && water.foamRange.some((amount) => amount > 0)) {
      defines['MAP_WATER_FOAM'] = '';
      uniforms['waterFoamMap'] = { value: texture(water.foamTexture, false) };
      uniforms['waterFoamShape'] = { value: [water.foamScale, water.foamDepth, water.foamWobble] };
      uniforms['waterFoamColor'] = { value: water.foamColor };
      uniforms['waterFoamRange'] = { value: water.foamRange };
    }
    if (water.debrisNormalTexture !== null && 'MAP_WATER_DEBRIS' in defines) {
      defines['MAP_WATER_DEBRIS_NORMAL'] = '';
      uniforms['waterDebrisNormalMap'] = { value: texture(water.debrisNormalTexture, false) };
      uniforms['waterDebrisNormalStrength'] = { value: water.debrisNormalStrength };
    }
    if (water.causticsEnabled && water.causticsStrength > 0 && 'MAP_WATER_OPAQUE_SCENE' in defines) {
      defines['MAP_WATER_CAUSTICS'] = '';
      uniforms['waterCausticShape'] = { value: [
        water.causticUvScale, water.causticDistortion, water.causticSharpness, water.causticDepthFalloff,
      ] };
      uniforms['waterCausticLight'] = { value: [water.causticsStrength, water.causticShadowCutoff] };
      uniforms['waterCausticsTint'] = { value: water.causticsTint };
    }
    return;
  }
  if (material.alpha === 'multiply' || material.alpha === 'mod2x') return;

  const emission = effects.selfIllum;
  if (emission?.maskTexture != null) {
    defines['MAP_SELF_ILLUM'] = '';
    if (emission.useSecondaryUv && batch.uvs2 !== null) {
      defines['MAP_SELF_ILLUM_UV2'] = '';
      defines['MAP_SECOND_UV'] = '';
    }
    const mask = texture(emission.maskTexture, true);
    if (mask.format === RedFormat) defines['MAP_SELF_ILLUM_MASK_RED'] = '';
    uniforms['selfIllumMask'] = { value: mask };
    uniforms['selfIllumTint'] = { value: emission.tint };
    uniforms['selfIllumLevels'] = { value: [emission.albedoFactor, emission.scale, emission.brightness] };
    uniforms['selfIllumScroll'] = { value: emission.scrollSpeed };
  }

  const foliage = effects.foliage;
  if (foliage == null) return;
  bindFoliageShading(material, batch, texture, defines, uniforms);
  if (foliage.wind === null || foliage.noiseMap === null || batch.colors === null || windVolume === undefined) return;
  defines['MAP_FOLIAGE_WIND'] = '';
  uniforms['foliageWindNoise'] = { value: windVolume(foliage.noiseMap) };
  if (foliage.wind.mode === 'sway') {
    defines['MAP_FOLIAGE_SWAY'] = '';
    uniforms['foliageSway'] = { value: foliage.wind.sway };
    uniforms['foliageFlutter'] = { value: foliage.wind.flutter };
  } else {
    if (foliage.wind.useEnvWind) defines['MAP_FOLIAGE_ENV_WIND'] = '';
    const [first, second] = foliage.wind.layers;
    uniforms['foliageNoiseScales'] = { value: new Float32Array([...first.scale, ...second.scale]) };
    uniforms['foliageNoiseSpeeds'] = { value: new Float32Array([...first.speed, ...second.speed]) };
    uniforms['foliageNoiseShape'] = { value: [first.strength, first.falloff, second.strength, second.falloff] };
  }
}

const TANGENT_FRAME = `
mat3 mapTangentFrame(vec2 uv, vec3 n, vec3 dx, vec3 dy) {
  vec2 u = dFdx(uv), v = dFdy(uv);
  float det = u.x * v.y - u.y * v.x;
  vec3 tangent = (dx * v.y - dy * u.y) * sign(det);
  tangent -= n * dot(tangent, n);
  float len = dot(tangent, tangent);
  if (len <= 1e-12) return mat3(vec3(0.0), vec3(0.0), n);
  tangent *= inversesqrt(len);
  return mat3(tangent, cross(n, tangent) * sign(det), n);
}
`;

/** Source v8.2 ambient + dominant direction. Limit grazing divisors by tilting
 * the lobe upwards before normalization, so a flat normal always returns one. */
export const DIRECTIONAL_LIGHTMAP_GLSL = `
float mapDirectionalLightmap(vec3 packedDirection, vec3 tangentNormal) {
  vec2 xy = packedDirection.rg * 2.0 - 1.0;
  const float minZ = 0.0872;
  const float maxXY = sqrt(1.0 - minZ * minZ);
  xy *= maxXY / max(maxXY, length(xy));
  float z = sqrt(max(1.0 - dot(xy, xy), minZ * minZ));
  return mix(max(dot(vec3(xy, z), tangentNormal), 0.0) / z, 1.0, packedDirection.b);
}
`;

/** The normal and AO can use different coordinate sets and affine transforms within a layer. */
export function bindSurfaceMaps(
  material: MapMaterial, batch: MapBatch, texture: (index: number, srgb: boolean) => Texture,
  whiteOcclusion: ReadonlySet<number>, defines: Defines, windVolume?: (index: number) => Data3DTexture,
): Uniforms {
  const uniforms: Uniforms = {};
  bindMaterialEffects(material, batch, texture, defines, uniforms, windVolume);
  if ((batch.light === null && batch.lightmapUvs === null)
    || material.water !== null || material.alpha === 'multiply' || material.alpha === 'mod2x') return uniforms;

  if (material.blend?.kind === 'height' && material.blend.layers.some(({ occlusion }) => occlusion !== undefined)) {
    const layers = material.blend.layers;
    defines['MAP_ENVIRONMENT_AO'] = '';
    uniforms['environmentAoLevels'] = { value: Array.from({ length: 3 }, (_, i) => layers[i]?.occlusion?.levels ?? [0, 1, 1]).flat() };
    uniforms['environmentAoBlend'] = { value: layers.slice(1).flatMap(({ occlusion }) => [occlusion?.combine ?? 0, occlusion?.replace ?? 1]) };
    const hasNormal = material.surfaceLayers.some(({ normalRoughness }) => normalRoughness !== null)
      || material.response?.detail.some(({ normal }) => normal !== null);
    if (hasNormal && layers.some(({ surface }) => surface !== undefined)) {
      defines['MAP_LAYER_SURFACE'] = '';
      const upperLayers = [layers[1]?.surface, layers[2]?.surface];
      uniforms['layerComposition'] = { value: upperLayers.flatMap((surface) => surface?.composition ?? [0, 1, 0, 1]) };
      if (upperLayers.some((surface) => surface?.bevel !== undefined)) {
        defines['MAP_LAYER_BEVEL'] = '';
        const bevels = upperLayers.map((surface) => surface?.bevel);
        uniforms['bevelShape'] = { value: bevels.flatMap((bevel) =>
          bevel === undefined ? [0, 1, 0, 0] : [bevel.spread, bevel.softness, bevel.offset, bevel.strength]) };
        uniforms['bevelCurveAndAmount'] = { value: bevels.flatMap((bevel) =>
          bevel === undefined ? [0, 0, 0] : [bevel.curve, ...bevel.layerAmount]) };
      }
    }
  }

  const normalSamplers = new Map<number, string>();
  for (const [index, layer] of material.surfaceLayers.entries()) {
    const sampleAo = layer.occlusion !== null && !(layer.occlusionChannel === 'r' && whiteOcclusion.has(layer.occlusion));
    if (layer.normalRoughness === null && !sampleAo) continue;
    defines['MAP_SURFACE_LAYERS'] = material.surfaceLayers.length;
    if (layer.normalRoughness !== null) {
      const name = `normalRoughness${index}`;
      const existing = normalSamplers.get(layer.normalRoughness);
      defines[`SURFACE_NORMAL_${index}`] = layer.normalUvSet;
      if (existing === undefined) {
        normalSamplers.set(layer.normalRoughness, name);
        uniforms[name] = { value: texture(layer.normalRoughness, false) };
      } else {
        // Multiple layers may sample the same normal texture at different UVs.
        defines[`SURFACE_NORMAL_MAP_${index}`] = existing;
        uniforms[name] = uniforms[existing]!;
      }
      uniforms[`normalRows${index}`] = { value: new Float32Array(layer.normalUv) };
    }
    if (sampleAo) {
      const blend = material.blend;
      const heightLayer = blend?.kind === 'height' ? blend.layers[index] : undefined;
      const color = heightLayer?.texture ?? (index === 0 ? material.texture : blend?.kind === 'mask' ? blend.layer2 : undefined);
      // Alpha is linear even on a colour texture. Reuse the bound sampler when
      // Source packs AO into an existing colour or height map. At matching UVs,
      // the albedo pass has already sampled that exact texel.
      let sampler = `occlusionMap${index}`;
      let texel: string | null = null;
      if (layer.occlusion === heightLayer?.height) {
        sampler = `layerHeight${index + 1}`;
        texel = `height${index + 1}`;
      } else if (layer.occlusion === color && layer.occlusionChannel === 'a') {
        sampler = index === 0 ? 'map' : `layerColor${index + 1}`;
        texel = heightLayer || blend?.kind === 'mask' ? `color${index + 1}` : 'sampledDiffuseColor';
      } else {
        uniforms[sampler] = { value: texture(layer.occlusion, false) };
      }
      const albedoUv = heightLayer?.uv ?? (blend?.kind === 'mask' ? (index === 0 ? blend.layer1Uv : blend.layer2Uv)
        : [material.uvScale[0], 0, material.uvOffset[0], 0, material.uvScale[1], material.uvOffset[1]]);
      const cached = texel !== null && layer.occlusionUvSet === (heightLayer?.uvSet ?? 1)
        && albedoUv.every((v, component) => v === layer.occlusionUv[component]);
      if (cached) defines[`SURFACE_CAPTURE_AO_${index}`] = `${texel}.${layer.occlusionChannel}`;
      else uniforms[`aoRows${index}`] = { value: new Float32Array(layer.occlusionUv) };
      defines[`SURFACE_AO_${index}`] = layer.occlusionUvSet;
      defines[`SURFACE_AO_MAP_${index}`] = sampler;
      defines[`SURFACE_AO_CHANNEL_${index}`] = layer.occlusionChannel;
    }
    const sets = new Set([layer.normalRoughness === null ? null : layer.normalUvSet, sampleAo ? layer.occlusionUvSet : null]);
    if (sets.has(0)) defines['MAP_SURFACE_PROJECTED'] = '';
    if (sets.has(2)) defines['MAP_SECOND_UV'] = '';
  }
  const detailTextures = new Map<number, string>();
  const detailModes = { environment: 0, mod2x: 1, overlay: 2, normal: 2, overlayNormal: 2, lightmapped: 3 } as const;
  for (const detail of material.response?.detail ?? []) {
    const index = detail.layer;
    const bind = (role: string, textureIndex: number | null) => {
      if (textureIndex === null) return;
      let sampler = detailTextures.get(textureIndex);
      if (sampler === undefined) {
        sampler = `detailTexture${detailTextures.size}`;
        detailTextures.set(textureIndex, sampler);
        uniforms[sampler] = { value: texture(textureIndex, false) };
      }
      defines[`DETAIL_${role}_${index}`] = sampler;
    };
    bind('COLOR', detail.color);
    bind('NORMAL', detail.normal);
    if (detail.mask !== null && !whiteOcclusion.has(detail.mask)) bind('MASK', detail.mask);
    defines['MAP_SURFACE_LAYERS'] = Math.max(Number(defines['MAP_SURFACE_LAYERS'] ?? 0), index + 1);
    defines[`DETAIL_UV_${index}`] = detail.uvSet;
    defines[`DETAIL_MODE_${index}`] = detailModes[detail.mode];
    if (detail.mode === 'lightmapped') uniforms[`detailTint${index}`] = { value: detail.tint };
    defines[`DETAIL_MASK_UV_${index}`] = detail.maskUvSet;
    if (detail.gamma22) defines[`DETAIL_GAMMA_${index}`] = '';
    if (detail.uvSet === 0) defines['MAP_SURFACE_PROJECTED'] = '';
    if (detail.uvSet === 2 || detail.maskUvSet === 2) defines['MAP_SECOND_UV'] = '';
    uniforms[`detailRows${index}`] = { value: new Float32Array(detail.uv) };
    uniforms[`detailBlend${index}`] = { value: [detail.blendFactor, detail.blendToFull, detail.strength] };
  }
  if ('MAP_SURFACE_LAYERS' in defines) uniforms['surfaceUvGrid'] = { value: new Vector4(...batch.uvStep, ...batch.uvOrigin) };
  return uniforms;
}

// Source 2's isotropic GGX, with the light's normalization carrying pi.
const MAP_DIRECT_SPECULAR = `
vec3 mapSunSpecular(vec3 n, vec3 view, float noL, float roughness, vec3 f0) {
  vec3 halfVector = sunDirection + view;
  halfVector *= inversesqrt(max(dot(halfVector, halfVector), 1e-8));
  float noH = clamp(dot(n, halfVector), 0.0, 1.0);
  float noV = clamp(dot(n, view), 0.0, 1.0);
  float voH = clamp(dot(view, halfVector), 0.0, 1.0);
  float alpha = max(roughness * roughness, 1e-4);
  float projected = noH * alpha;
  float distribution = min(alpha / ((1.0 - noH * noH) + projected * projected), 453.5);
  float smith = (roughness + 1.0) * (roughness + 1.0) * 0.125;
  float visibility = 0.25 / max(mix(noL, 1.0, smith) * mix(noV, 1.0, smith), 1e-4);
  vec3 fresnel = mix(f0, vec3(1.0), pow(1.0 - voH, 5.0));
  return distribution * distribution * visibility * fresnel;
}
`;

const DETAIL_NORMAL = `
vec3 mapDecodeDetailNormal(vec2 encoded) {
  vec2 hemi = vec2(encoded.x + encoded.y - 256.0 / 255.0, encoded.y - encoded.x);
  return normalize(vec3(hemi, 1.0 - abs(hemi.x) - abs(hemi.y)));
}
`;

const PROJECTED_DETAIL = `
vec3 mapDetailPlane(sampler2D sheet, vec3 p, vec3 x, vec3 y, int axis, vec2 scale) {
  const vec3 U[3] = vec3[](vec3(-1, 0, 0), vec3(0, 1, 0), vec3(-1, 0, 0));
  const vec3 V[3] = vec3[](vec3(0, 0, 1), vec3(0, -1, 0), vec3(0, 0, 1));
  vec2 uv = axis == 0 ? p.yz : axis == 1 ? p.xz : p.xy;
  vec2 dx = axis == 0 ? x.yz : axis == 1 ? x.xz : x.xy;
  vec2 dy = axis == 0 ? y.yz : axis == 1 ? y.xz : y.xy;
  vec3 detail = mapDecodeDetailNormal(textureGrad(sheet, uv * scale, dx * scale, dy * scale).rg);
  return (axis == 0 ? U[1] : U[0]) * detail.x - (axis == 2 ? V[1] : V[2]) * detail.y;
}
vec3 mapProjectedDetail(sampler2D sheet, vec3 n, vec2 scale) {
  vec3 face = abs(vec3(n.x, -n.z, n.y));
  int major = face.x >= face.y && face.x >= face.z ? 0 : face.y >= face.z ? 1 : 2;
  int median = major == 0 ? (face.y >= face.z ? 1 : 2)
    : major == 1 ? (face.z >= face.x ? 2 : 0) : (face.x >= face.y ? 0 : 1);
  float first = major == 0 ? face.x : major == 1 ? face.y : face.z;
  float second = median == 0 ? face.x : median == 1 ? face.y : face.z;
  vec2 weights = clamp((vec2(first, second) - 0.5773) * 2.3657441, 0.0, 1.0);
  weights = weights.x + weights.y > 1e-5 ? weights / (weights.x + weights.y) : vec2(1.0, 0.0);
  vec3 p = vSourcePosition * vec3(-1.0, 1.0, -1.0) / 64.0;
  vec3 x = dFdx(p), y = dFdy(p);
  vec3 offset = mapDetailPlane(sheet, p, x, y, major, scale) * weights.x;
  if (weights.y > 0.0) offset += mapDetailPlane(sheet, p, x, y, median, scale) * weights.y;
  return normalize(n + vec3(offset.x, offset.z, -offset.y));
}
`;

const DETAIL_COLOR = `
vec3 mapDetailOverlay(vec3 albedo, vec3 detail, bool gamma22) {
  vec3 encoded = gamma22 ? pow(max(albedo, vec3(0.0)), vec3(1.0 / 2.2)) : sRGBTransferOETF(vec4(albedo, 1.0)).rgb;
  vec3 color = detail * 0.9961;
  vec3 overlay = mix(2.0 * color * encoded, 1.0 - 2.0 * (1.0 - color) * (1.0 - encoded),
    greaterThanEqual(encoded, vec3(0.5)));
  return gamma22 ? pow(max(overlay, vec3(0.0)), vec3(2.2)) : sRGBTransferEOTF(vec4(overlay, 1.0)).rgb;
}
`;

// Generate just the samples present on this material. The same defines key Three's program cache.
export function surfaceResponseShader(defines: Readonly<Defines>): string {
  const count = Number(defines['MAP_SURFACE_LAYERS'] ?? 0);
  if (count === 0) {
    return (defines['MAP_FOLIAGE_SURFACE'] === undefined ? '' : FOLIAGE_NORMAL_GLSL)
      + (defines['MAP_PARALLAX'] === undefined ? '' : TANGENT_FRAME);
  }
  const wet = defines['MAP_WETNESS'] !== undefined;
  const environmentAo = defines['MAP_ENVIRONMENT_AO'] !== undefined;
  const layerSurface = defines['MAP_LAYER_SURFACE'] !== undefined;
  const declarations: string[] = [];
  const facingNormals: string[] = [];
  const samples: string[] = [];
  const coord = (set: string | number, rows: string) => {
    const uv = ['surfaceProjection', 'vSurfaceUv.xy', 'vSurfaceUv.zw'][Number(set)];
    return `surfaceCoord(${uv}, ${rows})`;
  };
  let hasNormal = false;
  let hasDetailNormal = false;
  let hasDetailColor = false;
  let hasProjectedDetail = false;
  const normalSamplers = new Set<string>();
  const detailSamplers = new Set<string | number>();
  const lightmappedDetails: number[] = [];
  for (let index = 0; index < count; index += 1) {
    const normal = defines[`SURFACE_NORMAL_${index}`];
    const ao = defines[`SURFACE_AO_${index}`];
    const weight = `surfaceWeights[${index}]`;
    const detailNormal = defines[`DETAIL_NORMAL_${index}`];
    const detailColor = defines[`DETAIL_COLOR_${index}`];
    const detailSet = defines[`DETAIL_UV_${index}`];
    const mode = defines[`DETAIL_MODE_${index}`];
    if (layerSurface && index < 2) {
      const getNormal = normal === undefined ? 'return face;' : `
        vec3 axis = abs(vec3(face.x, -face.z, face.y));
        vec3 p = vSourcePosition * vec3(-1.0, 1.0, -1.0) / 64.0;
        vec2 surfaceProjection = axis.x > axis.y && axis.x > axis.z ? p.yz : (axis.y > axis.z ? p.xz : p.xy);
        vec2 uv = ${coord(normal, `normalRows${index}`)};
        vec3 dx = -dFdx(vMapView) * mat3(viewMatrix);
        vec3 dy = -dFdy(vMapView) * mat3(viewMatrix);
        return mapTangentFrame(uv, face, dx, dy) * mapDecodeDetailNormal(
          texture2D(${defines[`SURFACE_NORMAL_MAP_${index}`] ?? `normalRoughness${index}`}, uv).rg);`;
      facingNormals.push(`vec3 mapFacingLayerNormal${index}(vec3 face) { ${getNormal} }`);
    }
    if (normal !== undefined || detailNormal !== undefined || layerSurface) {
      hasNormal = true;
      samples.push(`vec3 layerNormal${index} = normal;`);
    }
    if (normal !== undefined) {
      const sampler = String(defines[`SURFACE_NORMAL_MAP_${index}`] ?? `normalRoughness${index}`);
      normalSamplers.add(sampler);
      declarations.push(`uniform vec3 normalRows${index}[2];`);
      samples.push(`
        vec2 uv${index} = ${coord(normal, `normalRows${index}`)};
        vec3 nr${index} = texture2D(${sampler}, uv${index}).rgb;
        ${layerSurface ? `
          vec3 encodedNormal${index} = mapDecodeDetailNormal(nr${index}.rg);
          vec2 slope${index} = encodedNormal${index}.xy / max(abs(encodedNormal${index}.z),
            max(abs(encodedNormal${index}.x), abs(encodedNormal${index}.y)) / 128.0);
          layerNormal${index} = normalize(mapTangentFrame(uv${index}, normal, dx, dy) * vec3(slope${index}, 1.0));
          layerRoughness[${index}] = nr${index}.b;` :
          `layerNormal${index} = mappedSurfaceNormal(nr${index}.rg, uv${index}, normal, dx, dy);`}
        roughness += ${weight} * (nr${index}.b - 1.0);
        #ifdef MAP_BORDER_ROUGHNESS
          borderLayerRoughness[${index}] = nr${index}.b;
        #endif
        specularWeight += ${weight};`);
    }
    if (detailSet !== undefined) {
      const mask = defines[`DETAIL_MASK_${index}`];
      for (const sampler of [mask, detailNormal, detailColor]) {
        if (sampler !== undefined) detailSamplers.add(sampler);
      }
      declarations.push(`uniform vec3 detailRows${index}[2]; uniform vec3 detailBlend${index};`);
      const maskUv = defines[`DETAIL_MASK_UV_${index}`] === 2 ? 'vSurfaceUv.zw' : 'vMapUv';
      if (mode !== 0 && mode !== 3) {
        const sample = mask === undefined ? '1.0' : `texture2D(${mask}, ${maskUv}).r`;
        samples.push(`float detailAmount${index} = detailBlend${index}.x * max(${sample}, detailBlend${index}.y);`);
      }
      if (detailSet !== 0 || detailColor !== undefined) {
        samples.push(`vec2 detailUv${index} = ${coord(detailSet, `detailRows${index}`)};`);
      }
      if (detailColor !== undefined) {
        const color = `texture2D(${detailColor}, detailUv${index}).rgb`;
        if (mode === 3) {
          lightmappedDetails.push(index);
          declarations.push(`uniform vec3 detailTint${index};`);
          samples.push(`vec3 lightmappedDetail${index} = ${color} * detailTint${index};`);
        } else {
          hasDetailColor ||= mode === 2;
          const gamma22 = defines[`DETAIL_GAMMA_${index}`] !== undefined;
          const target = mode === 1 ? `albedo * (${color} * 1.9922)` : `mapDetailOverlay(albedo, ${color}, ${gamma22})`;
          samples.push(`albedo = mix(albedo, ${target}, detailAmount${index} * ${weight});`);
        }
      }
      if (detailNormal !== undefined) {
        hasDetailNormal = true;
        const layer = `layerNormal${index}`;
        if (mode === 0) {
          hasProjectedDetail ||= detailSet === 0;
          const detail = detailSet === 0
            ? `mapProjectedDetail(${detailNormal}, normal, vec2(detailRows${index}[0].x, detailRows${index}[1].y))`
            : `mappedSurfaceNormal(texture2D(${detailNormal}, detailUv${index}).rg, detailUv${index}, normal, dx, dy)`;
          samples.push(`
            vec3 detailWorld${index} = normalize(mix(normal, ${detail}, detailBlend${index}.z));
            ${layer} = normalize(${layer} + detailWorld${index} - normal);`);
        } else {
          samples.push(`
            mat3 frame${index} = mapTangentFrame(vSurfaceUv.xy, normal, dx, dy);
            vec3 base${index} = ${layer} * frame${index};
            vec3 bump${index} = mapDecodeDetailNormal(texture2D(${detailNormal}, detailUv${index}).rg);
            bump${index} = mix(vec3(0.0, 0.0, 1.0), bump${index}, detailAmount${index} * detailBlend${index}.z);
            vec3 combined${index} = base${index} + vec3(base${index}.z * bump${index}.xy, 0.0);
            ${layer} = normalize(frame${index} * combined${index});`);
        }
      }
    }
    if (!layerSurface && (normal !== undefined || detailNormal !== undefined)) {
      samples.push(`mappedNormal += ${weight} * (layerNormal${index} - normal);`);
    }
    let occlusionSample: string | undefined;
    if (defines[`SURFACE_CAPTURE_AO_${index}`] !== undefined) {
      occlusionSample = `surfacePackedAo[${index}]`;
    } else if (ao !== undefined) {
      const sampler = defines[`SURFACE_AO_MAP_${index}`];
      if (sampler === `occlusionMap${index}`) declarations.push(`uniform sampler2D ${sampler};`);
      declarations.push(`uniform vec3 aoRows${index}[2];`);
      const channel = defines[`SURFACE_AO_CHANNEL_${index}`];
      const uv = coord(ao, `aoRows${index}`);
      const slice = sampler === `layerHeight${index + 1}` ? defines[`MAP_HEIGHT_SLICE_${index + 1}`] : undefined;
      const read = slice === undefined ? `texture2D(${sampler}, ${uv})` : `texture(layerHeightArray, vec3(${uv}, float(${slice})))`;
      occlusionSample = `${read}.${channel}`;
    }
    if (environmentAo) {
      samples.push(`float aoLayer${index} = remapEnvironmentAo(${occlusionSample ?? '1.0'}, environmentAoLevels[${index}]);`);
      if (index === 0) samples.push('occlusion = aoLayer0;');
      else samples.push(`occlusion = combineEnvironmentAo(occlusion, aoLayer${index}, environmentAoWeights[${index - 1}], environmentAoBlend[${index - 1}]);`);
    } else if (occlusionSample !== undefined) {
      samples.push(`occlusion += ${weight} * (${occlusionSample} - 1.0);`);
    }
  }
  if (layerSurface) {
    samples.push('mappedNormal = layerNormal0; roughness = layerRoughness.x;');
    for (let index = 1; index < count; index += 1) {
      samples.push(`combineLayerSurface(${index - 1}, normal, layerNormal${index}, layerRoughness[${index}],
        mappedNormal, roughness);`);
    }
  }
  const [firstDetail, secondDetail] = lightmappedDetails;
  if (firstDetail !== undefined) {
    const color = secondDetail === undefined ? `lightmappedDetail${firstDetail}`
      : `mix(lightmappedDetail${firstDetail}, lightmappedDetail${secondDetail}, surfaceWeights.y)`;
    const strength = secondDetail === undefined ? `detailBlend${firstDetail}.x`
      : `mix(detailBlend${firstDetail}.x, detailBlend${secondDetail}.x, surfaceWeights.y)`;
    samples.push(`albedo *= mix(vec3(1.0), 2.0 * ${color}, ${strength});`);
  }
  return `
${declarations.join('\n')}
${[...normalSamplers].map((sampler) => `uniform sampler2D ${sampler};`).join('\n')}
${[...detailSamplers].map((sampler) => `uniform sampler2D ${sampler};`).join('\n')}
${environmentAo ? `
uniform vec3 environmentAoLevels[3];
uniform vec2 environmentAoBlend[2];

float remapEnvironmentAo(float alpha, vec3 levels) {
  float value = levels.y == 0.0 ? 1.0 : pow(alpha, levels.y);
  return clamp(mix(levels.x, levels.z, value), 0.0, 1.0);
}

float combineEnvironmentAo(float below, float above, float weight, vec2 composition) {
  if (weight <= 0.05) return below;
  return mix(below * mix(1.0, above, weight * composition.x), above, weight * composition.y);
}` : ''}
varying vec4 vSurfaceUv;
#ifdef MAP_WET_HEIGHT
  uniform vec3 wetHeightUv[2];
  uniform vec2 wetHeightBand;
  #ifdef MAP_WET_HEIGHT_SHARED
    #define wetHeightMap MAP_WET_HEIGHT_SHARED
  #else
    uniform sampler2D wetHeightMap;
  #endif
#endif
#ifdef MAP_SURFACE_MOTION
  uniform vec4 surfaceMotion;
#endif
vec2 surfaceCoord(vec2 uv, vec3 rows[2]) {
  vec3 p = vec3(uv, 1.0);
  vec2 result = vec2(dot(rows[0], p), dot(rows[1], p));
  #ifdef MAP_SURFACE_MOTION
    result = result * surfaceMotion.xy + surfaceMotion.zw;
  #endif
  return result;
}
${FOLIAGE_NORMAL_GLSL}${FOLIAGE_REFLECTION_GLSL}
${hasNormal || wet ? SURFACE_LIGHTING + MAP_DIRECT_SPECULAR : ''}
${hasDetailNormal || layerSurface || defines['MAP_PARALLAX'] !== undefined || defines['MAP_DIRECTIONAL_LIGHTMAP'] !== undefined ? TANGENT_FRAME : ''}
${hasDetailNormal || layerSurface ? DETAIL_NORMAL : ''}
${facingNormals.join('\n')}
${hasProjectedDetail ? PROJECTED_DETAIL : ''}
${hasDetailColor ? DETAIL_COLOR : ''}
#ifdef MAP_DIRECTIONAL_LIGHTMAP
uniform sampler2D directionalMap;
${DIRECTIONAL_LIGHTMAP_GLSL}
#endif
vec3 shadeMappedSurface(vec3 albedo, vec3 normal, float metalness) {
  float occlusion = 1.0;
  vec3 mappedNormal = normal;
  #ifdef MAP_SURFACE_PROJECTED
    vec3 face = abs(vec3(normal.x, -normal.z, normal.y));
    vec3 p = vSourcePosition * vec3(-1.0, 1.0, -1.0) / 64.0;
    vec2 surfaceProjection = face.x > face.y && face.x > face.z ? p.yz : (face.y > face.z ? p.xz : p.xy);
  #endif
  ${hasNormal || wet ? `vec3 dx = -dFdx(vMapView) * mat3(viewMatrix);
  vec3 dy = -dFdy(vMapView) * mat3(viewMatrix);
  float roughness = 1.0;
  float specularWeight = ${hasNormal ? '0.0' : '1.0'};` : ''}
  #ifdef MAP_BORDER_ROUGHNESS
    vec3 borderLayerRoughness = vec3(1.0);
  #endif
  ${layerSurface ? 'vec3 layerRoughness = vec3(1.0);' : ''}
  ${samples.join('\n')}
  mappedNormal = dot(mappedNormal, mappedNormal) > 1e-8 ? normalize(mappedNormal) : normal;
  float reflectance = mapReflectance;
  vec3 ambientNormal = mappedNormal;
  #if defined(MAP_BORDER_ROUGHNESS) && !defined(MAP_LAYER_SURFACE) && ${hasNormal ? '1' : '0'}
    roughness = mapBorderRoughness(borderLayerRoughness, surfaceWeights);
  #endif
  #ifdef MAP_WETNESS
    #ifndef MAP_BLEND_HEIGHT
      wetDarkeningStrength = wetDarkening.x;
    #endif
    #ifdef MAP_WET_HEIGHT
      #if MAP_WET_HEIGHT == 0
        float wetRawHeight = texture2D(wetHeightMap, surfaceCoord(surfaceProjection, wetHeightUv)).r;
      #else
        float wetRawHeight = texture2D(wetHeightMap, surfaceCoord(vSurfaceUv.xy, wetHeightUv)).r;
      #endif
      wetHeight = wetLayerHeight(wetRawHeight, wetHeightBand);
    #endif
    float puddleScattering;
    specularWeight = max(specularWeight, applyMapWetness(normal, albedo, mappedNormal, ambientNormal, puddleScattering,
      roughness, occlusion, reflectance));
  #endif
  float directional = 1.0;
  #ifdef MAP_DIRECTIONAL_LIGHTMAP
    vec3 tangentNormal = ${wet ? 'ambientNormal' : 'mappedNormal'} * mapTangentFrame(vSurfaceUv.xy, normal, dx, dy);
    directional = mapDirectionalLightmap(texture2D(directionalMap, vLightmapUv).rgb, tangentNormal);
  #endif
  vec4 light = mapLighting(directional);
  #ifdef MAP_PIXEL_PROBES
    light = mapPixelProbeLight(light, normal);
  #endif
  float noL = max(dot(mappedNormal, sunDirection), 0.0);
  float sunVisibility = mapSunVisibility(light.a, noL, normal);
  vec3 diffuse = albedo * (1.0 - metalness);
  #ifdef MAP_FOLIAGE_SURFACE
    vec2 foliageLighting = mapFoliageVertexResponse();
    occlusion *= foliageLighting.x;
    diffuse *= foliageLighting.y;
  #endif
  vec3 direct = diffuse;
  float roughnessForLocal = 0.5;
  vec3 indirect = diffuse * light.rgb * occlusion;
  ${hasNormal || wet ? `
  vec3 view = normalize(vMapView) * mat3(viewMatrix);
  #if defined(MAP_FOLIAGE_SURFACE)
    vec2 foliageRoughness = mapFoliageRoughness(vec2(roughness), normal);
    roughness = foliageRoughness.x;
  #elif defined(MAP_SPECULAR_AA)
    vec3 nx = dFdx(mappedNormal), ny = dFdy(mappedNormal);
    float variance = min(0.25 * (dot(nx, nx) + dot(ny, ny)), 0.18);
    roughness = sqrt(min(1.0, roughness * roughness + variance));
  #endif
  roughness = clamp(roughness, 0.0, 1.0);
  roughnessForLocal = roughness;
  vec3 f0 = mix(vec3(reflectance), albedo, metalness);
  #ifdef MAP_FOLIAGE_SURFACE
    direct += occlusion * specularWeight * mapFoliageSunSpecular(mappedNormal, view, roughness, f0);
  #else
    direct += specularWeight * mapSunSpecular(mappedNormal, view, noL, roughness, f0);
  #endif
  #ifdef MAP_GLASS
    mapGlassNormal = mappedNormal;
    mapPaneRoughness = mix(mapGlassRoughness, roughness, specularWeight);
  #elif defined(MAP_LOCAL_REFLECTION)
    if (specularWeight > 0.001) {
      #ifdef MAP_FOLIAGE_SURFACE
        indirect += occlusion * specularWeight * mapFoliageReflection(mappedNormal, view, dot(foliageRoughness, vec2(0.5)), f0,
          sunColor * noL * sunVisibility, light.rgb);
      #else
      #ifdef MAP_ENVIRONMENT_BRDF
        vec3 multi;
        vec3 single = mapEnvironmentBrdf(f0, dot(mappedNormal, view), roughness, multi) * specularWeight;
        multi *= specularWeight;
        vec3 ray = mapSpecularDirection(mappedNormal, view, roughness);
      #else
        vec3 multi = vec3(0.0);
        vec3 single = mapEnvironmentFresnel(f0, dot(mappedNormal, view), roughness) * specularWeight;
        vec3 ray = reflect(-view, mappedNormal);
      #endif
      vec3 reflected = sampleSurfaceReflection(mapWorldPosition(), ray, mappedNormal, roughness, metalness, light.rgb);
      #ifdef MAP_WETNESS
        vec3 specular = (single + multi) * reflected;
      #else
        vec3 specular = single * reflected + multi * light.rgb;
      #endif
      indirect = indirect * max(1.0 - single - multi, 0.0) + specular * occlusion;
      #endif
    }
  #endif` : ''}
  vec3 result = indirect + direct * sunColor * (noL * sunVisibility) + diffuse * mapPointLighting(mappedNormal);
  #ifdef MAP_WETNESS
    result += diffuse * sunColor * sunVisibility * (mapPuddleDiffuse(ambientNormal, mappedNormal, sunDirection, puddleScattering) - noL);
  #endif
  #ifdef MAP_FOLIAGE_TRANSMISSIVE
    vec3 localTransmitted = vec3(0.0);
  #endif
  #ifdef MAP_BAKED_LOCAL_LIGHTS
    result += mapLocalContribution(mappedNormal, roughnessForLocal, mix(vec3(reflectance), albedo, metalness), diffuse
      #ifdef MAP_WETNESS
        , ambientNormal, puddleScattering
      #endif
      #ifdef MAP_FOLIAGE_TRANSMISSIVE
        , normal, localTransmitted
      #endif
    );
  #endif
  #ifdef MAP_FOLIAGE_TRANSMISSIVE
    result += mapFoliageTransmission(albedo, normal, light.a, localTransmitted);
  #endif
  return result;
}
`;
}

export const PARALLAX_GLSL = `
#ifdef MAP_PARALLAX
uniform sampler2D mapParallaxMaskTexture;
uniform sampler2D mapParallaxLayer1;
uniform sampler2D mapParallaxLayer2;
uniform vec4 mapParallaxShape[2];
uniform vec3 mapParallaxTint[2];
uniform float mapParallaxFresnel;
vec3 mapParallax(vec3 outside) {
  vec3 n = mapNormal();
  vec3 view = normalize(vMapView) * mat3(viewMatrix);
  vec3 dx = -dFdx(vMapView) * mat3(viewMatrix), dy = -dFdy(vMapView) * mat3(viewMatrix);
  mat3 frame = mapTangentFrame(vMapUv, n, dx, dy);
  float noV = clamp(dot(view, n), 0.025, 1.0);
  vec2 shift = (view * frame).xy * pow(noV, -0.3);
  vec2 refraction = vec2(0.0);
  float rough = 0.0;
  #ifdef SURFACE_NORMAL_0
    vec3 texel = texture2D(normalRoughness0, surfaceCoord(vSurfaceUv.xy, normalRows0)).rgb;
    vec2 hemi = vec2(texel.x + texel.y - 256.0 / 255.0, texel.x - texel.y);
    refraction = normalize(vec3(hemi, 1.0 - abs(hemi.x) - abs(hemi.y))).xy;
    rough = texel.b;
  #endif
  vec4 shape1 = mapParallaxShape[0], shape2 = mapParallaxShape[1];
  vec4 a = texture2D(mapParallaxLayer1, vMapUv + shift * shape1.x + refraction * shape1.y, mix(shape1.z, shape1.w, rough));
  vec3 b = texture2D(mapParallaxLayer2, vMapUv + shift * shape2.x + refraction * shape2.y, mix(shape2.z, shape2.w, rough)).rgb;
  mapParallaxMask = texture2D(mapParallaxMaskTexture, vMapUv).r;
  mapParallaxEmission = mix(b * mapParallaxTint[1] * pow(noV, mapParallaxFresnel), a.rgb * mapParallaxTint[0], a.a) * (1.0 - mapParallaxMask);
  return mix(mix(b, a.rgb, a.a), outside, mapParallaxMask);
}
#endif
`;
