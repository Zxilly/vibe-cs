import { Vector4, type Texture } from 'three';

import type { MapBatch, MapMaterial } from '../../data/mapSceneBinary';
import type { Uniforms } from './mapSceneMaterials';

type Defines = Record<string, string | number>;

/** The normal and AO can use different coordinate sets and affine transforms within a layer. */
export function bindSurfaceMaps(
  material: MapMaterial, batch: MapBatch, texture: (index: number, srgb: boolean) => Texture,
  whiteOcclusion: ReadonlySet<number>, defines: Defines,
): Uniforms {
  const uniforms: Uniforms = {};
  if (material.surfaceLayers.length === 0 || (batch.light === null && batch.lightmapUvs === null)
    || material.water !== null || material.alpha === 'multiply' || material.alpha === 'mod2x') return uniforms;

  for (const [index, layer] of material.surfaceLayers.entries()) {
    const sampleAo = layer.occlusion !== null && !(layer.occlusionChannel === 'r' && whiteOcclusion.has(layer.occlusion));
    if (layer.normalRoughness === null && !sampleAo) continue;
    defines['MAP_SURFACE_LAYERS'] = material.surfaceLayers.length;
    if (layer.normalRoughness !== null) {
      defines[`SURFACE_NORMAL_${index}`] = layer.normalUvSet;
      uniforms[`normalRoughness${index}`] = { value: texture(layer.normalRoughness, false) };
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
    const sets = [layer.normalRoughness === null ? null : layer.normalUvSet, sampleAo ? layer.occlusionUvSet : null];
    if (sets.includes(0)) defines['MAP_SURFACE_PROJECTED'] = '';
    if (sets.includes(2)) defines['MAP_SECOND_UV'] = '';
  }
  if ('MAP_SURFACE_LAYERS' in defines) uniforms['surfaceUvGrid'] = { value: new Vector4(...batch.uvStep, ...batch.uvOrigin) };
  return uniforms;
}

// Generate just the samples present on this material. The same defines key Three's program cache.
export function surfaceResponseShader(defines: Readonly<Defines>): string {
  const count = Number(defines['MAP_SURFACE_LAYERS'] ?? 0);
  if (count === 0) return '';
  const declarations: string[] = [];
  const samples: string[] = [];
  const coord = (set: string | number, rows: string) => {
    const uv = ['surfaceProjection', 'vSurfaceUv.xy', 'vSurfaceUv.zw'][Number(set)];
    return `surfaceCoord(${uv}, ${rows})`;
  };
  let hasNormal = false;
  for (let index = 0; index < count; index += 1) {
    const normal = defines[`SURFACE_NORMAL_${index}`];
    const ao = defines[`SURFACE_AO_${index}`];
    const weight = `surfaceWeights[${index}]`;
    if (normal !== undefined) {
      hasNormal = true;
      declarations.push(`uniform sampler2D normalRoughness${index}; uniform vec3 normalRows${index}[2];`);
      samples.push(`
        vec2 uv${index} = ${coord(normal, `normalRows${index}`)};
        vec3 nr${index} = texture2D(normalRoughness${index}, uv${index}).rgb;
        mappedNormal += ${weight} * (mappedSurfaceNormal(nr${index}.rg, uv${index}, normal, dx, dy) - normal);
        roughness += ${weight} * (nr${index}.b - 1.0);
        specularWeight += ${weight};`);
    }
    if (defines[`SURFACE_CAPTURE_AO_${index}`] !== undefined) {
      samples.push(`occlusion += ${weight} * (surfacePackedAo[${index}] - 1.0);`);
    } else if (ao !== undefined) {
      const sampler = defines[`SURFACE_AO_MAP_${index}`];
      if (sampler === `occlusionMap${index}`) declarations.push(`uniform sampler2D ${sampler};`);
      declarations.push(`uniform vec3 aoRows${index}[2];`);
      const channel = defines[`SURFACE_AO_CHANNEL_${index}`];
      samples.push(`occlusion += ${weight} * (texture2D(${sampler}, ${coord(ao, `aoRows${index}`)}).${channel} - 1.0);`);
    }
  }
  return `
${declarations.join('\n')}
varying vec4 vSurfaceUv;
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
${hasNormal ? NORMAL_LIGHTING : ''}
vec3 shadeMappedSurface(vec3 albedo, vec3 normal, vec4 light) {
  float occlusion = 1.0;
  vec3 mappedNormal = normal;
  #ifdef MAP_SURFACE_PROJECTED
    vec3 face = abs(vec3(normal.x, -normal.z, normal.y));
    vec3 p = vSourcePosition * vec3(-1.0, 1.0, -1.0) / 64.0;
    vec2 surfaceProjection = face.x > face.y && face.x > face.z ? p.yz : (face.y > face.z ? p.xz : p.xy);
  #endif
  ${hasNormal ? `vec3 dx = -dFdx(vMapView) * mat3(viewMatrix);
  vec3 dy = -dFdy(vMapView) * mat3(viewMatrix);
  float roughness = 1.0;
  float specularWeight = 0.0;` : ''}
  ${samples.join('\n')}
  mappedNormal = dot(mappedNormal, mappedNormal) > 1e-8 ? normalize(mappedNormal) : normal;
  float noL = max(dot(mappedNormal, sunDirection), 0.0);
  float sunVisibility = light.a;
  #ifdef MAP_SMOKE_SHADOWS
    if (smokeShadowCount > 0 && noL > 0.0 && sunVisibility > 0.001) sunVisibility *= smokeSunTransmission();
  #endif
  vec3 direct = albedo;
  ${hasNormal ? `vec3 view = normalize(vMapView) * mat3(viewMatrix);
  direct += vec3(specularWeight * dielectricSunSpecular(mappedNormal, view, noL, roughness));` : ''}
  return albedo * light.rgb * occlusion + direct * sunColor * (noL * sunVisibility);
}
`;
}

// VRF's common/utils.slang and common/pbr.slang. The scene stores quantized
// geometry without tangents, so derive a frame from the actual mapped UV.
const NORMAL_LIGHTING = `
vec3 mappedSurfaceNormal(vec2 encoded, vec2 uv, vec3 n, vec3 dx, vec3 dy) {
  vec2 hemi = vec2(encoded.x + encoded.y - 256.0 / 255.0, encoded.y - encoded.x);
  vec3 mapN = vec3(hemi, 1.0 - abs(hemi.x) - abs(hemi.y));
  vec2 du = dFdx(uv);
  vec2 dv = dFdy(uv);
  float det = du.x * dv.y - du.y * dv.x;
  vec3 tangent = dx * dv.y - dy * du.y;
  float length2 = dot(tangent, tangent);
  if (det == 0.0 || length2 == 0.0) return n;
  // Retain handedness on mirrored islands and on the back of a two-sided face.
  tangent *= sign(det) * inversesqrt(length2);
  vec3 bitangent = cross(n, tangent) * sign(det);
  return normalize(tangent * mapN.x + bitangent * mapN.y + n * mapN.z);
}

float dielectricSunSpecular(vec3 n, vec3 view, float noL, float roughness) {
  vec3 h = sunDirection + view;
  h *= inversesqrt(max(dot(h, h), 1e-8));
  float noH = clamp(dot(n, h), 0.0, 1.0);
  float noV = clamp(dot(n, view), 0.0, 1.0);
  float voH = clamp(dot(view, h), 0.0, 1.0);
  float alpha = max(roughness * roughness, 0.002);
  float alpha2 = alpha * alpha;
  float d = (1.0 - noH * noH) + noH * noH * alpha2;
  float distribution = alpha2 / (d * d);
  float k = (roughness + 1.0) * (roughness + 1.0) / 8.0;
  float visibility = 0.25 / (mix(noL, 1.0, k) * mix(noV, 1.0, k));
  float fresnel = 0.04 + 0.96 * pow(1.0 - voH, 5.0);
  return distribution * visibility * fresnel;
}
`;
