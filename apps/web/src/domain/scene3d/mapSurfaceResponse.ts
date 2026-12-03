import { Vector4, type Texture } from 'three';

import type { MapBatch, MapMaterial } from '../../data/mapSceneBinary';
import type { Uniforms } from './mapSceneMaterials';
import { SURFACE_LIGHTING } from './surfaceLighting';

type Defines = Record<string, string | number>;

/** Match the filtered alpha histogram of each mip to the top level's coverage. */
export const ALPHA_COVERAGE_GLSL = `
#if defined(USE_ALPHATEST) && defined(MAP_ALPHA_MIPS)
uniform float mapAlphaCutoffs[MAP_ALPHA_MIPS];
float mapAlphaCutoff() {
  vec2 size = vec2(textureSize(map, 0));
  vec2 x = dFdx(vMapUv) * size, y = dFdy(vMapUv) * size;
  vec2 axes = vec2(dot(x, x), dot(y, y));
  // The texture upload allows up to 4x anisotropy.
  float footprint = max(min(axes.x, axes.y), max(axes.x, axes.y) * 0.0625);
  float lod = clamp(0.5 * log2(max(footprint, 1.0)), 0.0, float(MAP_ALPHA_MIPS - 1));
  int low = int(lod);
  return mix(mapAlphaCutoffs[low], mapAlphaCutoffs[min(low + 1, MAP_ALPHA_MIPS - 1)], fract(lod));
}
#endif
`;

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
  xy *= min(1.0, 0.9961947 * inversesqrt(max(dot(xy, xy), 1e-8)));
  float z = sqrt(max(1.0 - dot(xy, xy), 0.007596));
  return mix(max(dot(vec3(xy, z), tangentNormal), 0.0) / z, 1.0, packedDirection.b);
}
`;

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
  if (count === 0) return defines['MAP_PARALLAX'] === undefined ? '' : TANGENT_FRAME;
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
${hasNormal ? SURFACE_LIGHTING : ''}
${defines['MAP_PARALLAX'] !== undefined || (defines['MAP_DIRECTIONAL_LIGHTMAP'] !== undefined
  && defines['MAP_DIRECTIONAL_PRIMARY'] === undefined) ? TANGENT_FRAME : ''}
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
  ${hasNormal ? `vec3 dx = -dFdx(vMapView) * mat3(viewMatrix);
  vec3 dy = -dFdy(vMapView) * mat3(viewMatrix);
  float roughness = 1.0;
  float specularWeight = 0.0;` : ''}
  ${samples.join('\n')}
  mappedNormal = dot(mappedNormal, mappedNormal) > 1e-8 ? normalize(mappedNormal) : normal;
  float directional = 1.0;
  #ifdef MAP_DIRECTIONAL_LIGHTMAP
    #ifdef MAP_DIRECTIONAL_PRIMARY
      vec2 hemi = vec2(nr0.x + nr0.y - 256.0 / 255.0, nr0.y - nr0.x);
      vec3 tangentNormal = normalize(vec3(hemi, 1.0 - abs(hemi.x) - abs(hemi.y)));
    #else
      vec3 tangentNormal = mappedNormal * mapTangentFrame(vMapUv, normal, dx, dy);
    #endif
    directional = mapDirectionalLightmap(texture2D(directionalMap, vLightmapUv).rgb, tangentNormal);
  #endif
  vec4 light = mapLighting(directional);
  float noL = max(dot(mappedNormal, sunDirection), 0.0);
  float sunVisibility = light.a;
  #ifdef MAP_SMOKE_SHADOWS
    if (smokeShadowCount > 0 && noL > 0.0 && sunVisibility > 0.001) sunVisibility *= smokeSunTransmission();
  #endif
  vec3 diffuse = albedo * (1.0 - metalness);
  vec3 direct = diffuse;
  vec3 indirect = diffuse * light.rgb * occlusion;
  ${hasNormal ? `
  vec3 view = normalize(vMapView) * mat3(viewMatrix);
  #ifdef MAP_SPECULAR_AA
    vec3 nx = dFdx(mappedNormal), ny = dFdy(mappedNormal);
    float variance = min(0.25 * (dot(nx, nx) + dot(ny, ny)), 0.18);
    roughness = sqrt(min(1.0, roughness * roughness + variance));
  #endif
  vec3 f0 = mix(vec3(0.04), albedo, metalness);
  direct += specularWeight * surfaceSunSpecular(mappedNormal, view, noL, roughness, f0);
  #ifdef MAP_GLASS
    mapGlassNormal = mappedNormal;
    mapPaneRoughness = mix(mapGlassRoughness, roughness, specularWeight);
  #elif defined(MAP_LOCAL_REFLECTION)
    float response = specularWeight * mix(1.0 - smoothstep(0.38, 0.56, roughness), 1.0, metalness);
    if (response > 0.001) {
      vec3 f = mapEnvironmentFresnel(f0, dot(mappedNormal, view), roughness) * response;
      vec3 reflection = sampleLocalReflection(mapWorldPosition(), reflect(-view, mappedNormal), roughness);
      indirect = indirect * (1.0 - f) + f * reflection * occlusion;
    }
  #endif` : ''}
  return indirect + direct * sunColor * (noL * sunVisibility);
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
