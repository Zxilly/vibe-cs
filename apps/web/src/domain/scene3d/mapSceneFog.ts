/**
 * Fog over every surface, in linear light before the post pass: CS2's gradient fog and cubemap fog as VRF's
 * fog.slang draws them for lightmap version 8.2, which measures the gradient by the full distance to the camera and
 * multiplies the cubemap fog's terms. Each material's shader picks how fog meets it (MapFogMode, VRF
 * surface_shading.slang FinishSurface): tinted, faded, a mod2x factor faded to grey, a mod2x factor mixed to grey by
 * its alpha and then tinted, or glass; water is tinted.
 *
 * Uniforms rather than defines switch the two fogs and the fog mode, so that every surface keeps one program whatever
 * the map and its materials.
 * The 3D skybox reads them in its own space: VRF's sky view converts distances and heights into the map's.
 */
import type { Texture } from 'three';

import type { MapCube } from '../../data/vmsc/sky';
import type { MapCubemapFog, MapGradientFog } from '../../data/vmsc/fog';
import type { Uniforms } from './mapSceneMaterials';
import { cubeLevels } from './mapSceneSky';

/** Needs SKY_LOOKUP and vMapView. */
export const FOG = `
uniform vec2 fogSpace;          // map units per world unit, map height at world height zero
uniform vec4 fogGradient;       // distance scale, distance bias, height scale, height bias
uniform vec4 fogGradientShape;  // distance exponent, height exponent, opacity (0 without the fog), start
uniform vec4 fogGradientColor;  // linear colour, culling height
uniform samplerCube fogCube;
uniform vec4 fogCubeDistance;   // offset, scale, exponent, LOD bias
uniform vec4 fogCubeHeight;     // offset, scale, exponent, culling height
uniform vec4 fogCubeShape;      // start, brightness, opacity (0 without the fog)
uniform vec4 fogCubeLevels;     // cos yaw, sin yaw, blurriest level, levels not shipped

struct MapFogPoint { vec3 offset; float distance; float height; };

MapFogPoint mapFogPoint() {
  // From the camera to the fragment, in world space.
  vec3 offset = -vMapView * mat3(viewMatrix);
  return MapFogPoint(offset, length(offset) * fogSpace.x, (cameraPosition.y + offset.y) * fogSpace.x + fogSpace.y);
}

/* Where a height term is above zero: on the side its scale points to. */
bool fogHeightInRange(float height, float scale, float culling) {
  return scale > 0.0 ? height > culling : scale < 0.0 ? height < culling : true;
}

vec4 gradientFog(MapFogPoint p) {
  vec2 terms = pow(clamp(vec2(p.distance, p.height) * fogGradient.xz + fogGradient.yw, 0.0001, 1.0), fogGradientShape.xy);
  return vec4(fogGradientColor.rgb, terms.x * terms.y * fogGradientShape.z);
}

vec4 cubemapFog(MapFogPoint p) {
  float x = pow(max(p.distance * fogCubeDistance.y + fogCubeDistance.x, 0.0001), fogCubeDistance.z);
  float y = pow(max(p.height * fogCubeHeight.y + fogCubeHeight.x, 0.0001), fogCubeHeight.z);
  float blend = clamp(x, 0.0, 1.0) * clamp(y, 0.0, 1.0);
  // Thin fog reads the cube blurred, from its 8 texel level; the shipped levels may start below the texture's own.
  float lod = max(clamp(1.0 - blend * fogCubeDistance.w, 0.0, 1.0) * fogCubeLevels.z - fogCubeLevels.w, 0.0);
  vec3 colour = textureLod(fogCube, skyLookup(p.offset, fogCubeLevels.xy), lod).rgb * fogCubeShape.y;
  return vec4(colour, blend * fogCubeShape.z);
}

bool hasGradientFog(MapFogPoint p) {
  return fogGradientShape.z > 0.0 && p.distance * p.distance > fogGradientShape.w * fogGradientShape.w
    && (fogGradientShape.y == 0.0 || fogHeightInRange(p.height, fogGradient.z, fogGradientColor.w));
}

bool hasCubemapFog(MapFogPoint p) {
  return fogCubeShape.z > 0.0 && p.distance * p.distance > fogCubeShape.x * fogCubeShape.x
    && fogHeightInRange(p.height, fogCubeHeight.y, fogCubeHeight.w);
}

/* A surface's light under the fog; coverage is the share of the pixel a premultiplied surface covers. */
vec3 mapFog(vec3 colour, float coverage) {
  MapFogPoint p = mapFogPoint();
  if (hasGradientFog(p)) {
    vec4 fog = gradientFog(p);
    colour = mix(colour, fog.rgb * coverage, fog.a);
  }
  if (hasCubemapFog(p)) {
    vec4 fog = cubemapFog(p);
    colour = mix(colour, fog.rgb * coverage, fog.a);
  }
  return colour;
}

/* How much of the light behind it the fog lets through. */
float mapFogAttenuation() {
  MapFogPoint p = mapFogPoint();
  float attenuation = 1.0;
  if (fogGradientShape.z > 0.0) attenuation *= 1.0 - gradientFog(p).a;
  if (fogCubeShape.z > 0.0) attenuation *= 1.0 - cubemapFog(p).a;
  return clamp(attenuation, 0.0, 1.0);
}

/* A mod2x factor fades out under fog, faster for a darker fog, and a saturated fog lifts it towards its own hue. */
vec4 fogLayerMod2x(vec4 colour, vec4 fog) {
  float low = min(min(fog.r, fog.g), fog.b);
  float high = max(max(fog.r, fog.g), fog.b);
  float saturation = high == 0.0 ? 0.0 : (high - low) / high;
  vec3 lifted = max(colour.rgb, fog.rgb * normalize(max(fog.rgb, vec3(0.0003))) * 1.06);
  float fade = mix(1.0, 2.0, pow(1.0 - clamp((low + high) * 0.5, 0.0, 1.0), 8.0));
  return vec4(mix(colour.rgb * 2.0, lifted, saturation * fog.a) * 0.5, colour.a * (1.0 - pow(fog.a, fade)));
}

vec4 mapFogMod2x(vec4 colour) {
  MapFogPoint p = mapFogPoint();
  if (fogGradientShape.z > 0.0) colour = fogLayerMod2x(colour, gradientFog(p));
  if (fogCubeShape.z > 0.0) colour = fogLayerMod2x(colour, cubemapFog(p));
  return colour;
}
`;

/** Where a view's fog is measured: the map's, or the 3D skybox's, whose units are `scale` map units. */
export interface FogSpace {
  /** Map units per world unit. */
  readonly scale: number;
  /** The map height at world height zero. */
  readonly offset: number;
}

export const MAP_FOG_SPACE: FogSpace = { scale: 1, offset: 0 };

/** The skybox at `origin` stands for the map's `reference`, `scale` times smaller (VRF SkyTransform, FogSpace). */
export const skyFogSpace = (reference: readonly number[], origin: readonly number[], scale: number): FogSpace =>
  ({ scale, offset: reference[2]! - origin[2]! * scale });

/** Where a height term is one and where it reaches zero: its scale and bias, none without a range. */
function heightTerm(start: number, end: number): { scale: number; bias: number } {
  if (start === end) return { scale: 0, bias: 1 };
  const scale = 1 / (start - end);
  return { scale, bias: -end * scale };
}

export interface FogSource {
  readonly gradient: MapGradientFog | null;
  readonly cubemap: MapCubemapFog | null;
  /** The cubemap fog's cube, and its upload. */
  readonly cube: MapCube | null;
  readonly texture: Texture | null;
}

/** Uniforms of one view's fog (VRF SceneGradientFog, SceneCubemapFog). */
export function fogUniforms({ gradient, cubemap, cube, texture }: FogSource, space: FogSpace): Uniforms {
  const uniforms: Uniforms = {
    fogSpace: { value: [space.scale, space.offset] },
    fogGradient: { value: [0, 0, 0, 1] },
    fogGradientShape: { value: [0, 0, 0, 0] },
    fogGradientColor: { value: [0, 0, 0, 0] },
    fogCube: { value: null },
    fogCubeDistance: { value: [0, 0, 0, 0] },
    fogCubeHeight: { value: [1, 0, 0, 0] },
    fogCubeShape: { value: [0, 0, 0, 0] },
    fogCubeLevels: { value: [1, 0, 0, 0] },
  };
  if (gradient !== null) {
    const scale = 1 / (gradient.end - gradient.start);
    const height = heightTerm(gradient.heightStart, gradient.heightEnd);
    uniforms['fogGradient']!.value = [scale, -gradient.start * scale, height.scale, height.bias];
    uniforms['fogGradientShape']!.value = [gradient.exponent, gradient.heightExponent, gradient.opacity, gradient.start];
    uniforms['fogGradientColor']!.value = [...gradient.color, gradient.heightEnd];
  }
  if (cubemap !== null && cube !== null) {
    const scale = 1 / (cubemap.end - cubemap.start);
    const height = heightTerm(cubemap.heightStart, cubemap.heightEnd);
    const yaw = cubemap.yaw * Math.PI / 180;
    uniforms['fogCube']!.value = texture;
    uniforms['fogCubeDistance']!.value = [-cubemap.start * scale, scale, cubemap.exponent, cubemap.lodBias];
    uniforms['fogCubeHeight']!.value = [height.bias, height.scale, cubemap.heightExponent, cubemap.heightEnd];
    uniforms['fogCubeShape']!.value = [cubemap.start, cubemap.brightness, cubemap.opacity, 0];
    uniforms['fogCubeLevels']!.value = [Math.cos(yaw), Math.sin(yaw), ...cubeLevels(cube)];
  }
  return uniforms;
}
