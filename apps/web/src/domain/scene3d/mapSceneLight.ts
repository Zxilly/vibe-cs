/**
 * The map's light: the lightmap atlas, the probes' light per vertex, the sun and the lights the game shades at run
 * time. GLSL pieces for the hooks of mapSceneShaders, and their uniforms.
 */
import { BufferAttribute, DataTexture, FloatType, NearestFilter, RedFormat, RGBAFormat, Vector3, Vector4, type Texture } from 'three';

import type { Triple } from '../../data/vmsc/fields';
import type { MapBatch } from '../../data/vmsc/geometry';
import type { MapLight, MapLighting } from '../../data/vmsc/lighting';
import type { Defines, Uniforms } from './mapSceneMaterials';
import { sourcePoint } from './sceneMath';

export const LIGHT_VARYINGS = `// A lit surface without a layer blend, water or projection may take the probes' light off its back and let light
// through. Derived from the defines that select the program, so it adds none.
#if defined(MAP_LIGHT_VERTEX) && !defined(MAP_BLEND_HEIGHT) && !defined(MAP_BLEND_MASK) && !defined(MAP_WATER) && !defined(MAP_PROJECTED)
  #define MAP_LIT_FROM_BEHIND
#endif
#ifdef MAP_LIGHT_SOURCE
  // An edge sample outside its triangle would read the neighbouring chart.
  centroid varying vec2 vLightmapUv;
  varying vec4 vMapShadows;
#endif
#ifdef MAP_LIGHT_VERTEX
  varying vec4 vMapLight;
#endif
#ifdef MAP_LIT_FROM_BEHIND
  varying vec3 vMapBackLight;
#endif`;

export const LIGHT_VERTEX_PARS = `#ifdef MAP_LIGHT_SOURCE
  // A batch's lightmap coordinates, or else its probes' baked shadows: it has at most one of the two, and either
  // shares a program with the other.
  attribute vec4 mapLightSource;
  uniform vec2 lightmapScale;
#endif
#ifdef MAP_LIGHT_VERTEX
  // The VMSC light stream stores irradiance as (rgb / 255)^2 * MAP_LIGHT_RANGE (map_scene/geometry.rs, docs/map-scene/lighting.md).
  #define MAP_LIGHT_RANGE 4.0
  attribute vec4 mapLight;
#endif
#ifdef MAP_LIT_FROM_BEHIND
  // The probes' light off the back, stored as mapLight's; zeros where the batch has none.
  attribute vec4 mapBackLight;
#endif`;

export const LIGHT_VERTEX = `#ifdef MAP_LIGHT_SOURCE
  vLightmapUv = mapLightSource.xy * lightmapScale;
  vMapShadows = mapLightSource;
#endif
#ifdef MAP_LIGHT_VERTEX
  vMapLight = vec4(mapLight.rgb * mapLight.rgb * MAP_LIGHT_RANGE, mapLight.a);
#endif
#ifdef MAP_LIT_FROM_BEHIND
  vMapBackLight = mapBackLight.rgb * mapBackLight.rgb * MAP_LIGHT_RANGE;
#endif`;

export const LIGHT_PARS = `uniform vec3 sunDirection;
uniform vec3 sunColor;
#ifdef MAP_LIGHT_SOURCE
  // Which of the two mapLightSource holds.
  uniform bool lightmapped;
  uniform sampler2D irradianceMap;
  uniform sampler2D shadowMap;
  // Picks the sun's channel of shadowMap; zero when the sun has no baked shadows.
  uniform vec4 sunShadowMask;
  // The same rule as UNBAKED_BELOW and BAKED_FROM of map_render/probes.rs.
  #define MAP_UNBAKED_BELOW (1.0 / 1024.0)
  #define MAP_BAKED_FROM (1.0 / 256.0)
#endif
#ifdef MAP_LIGHTS
  // LIGHT_TEXELS texels a light, a row each (createSceneLights).
  uniform highp sampler2D lightData;
  // A cell's lightCellCapacity texels hold the indices of the lights reaching into it plus one; zero ends the list.
  uniform highp sampler2D lightCells;
  uniform int lightCellCapacity;
  uniform vec3 lightGridOrigin;
  uniform vec3 lightGridStep;
  uniform ivec3 lightGridSize;
#endif`;

/** Needs SKY_LOOKUP. */
export const MAP_LIGHTING = `/* Irradiance in rgb and the visible share of the sun. */
vec4 mapLighting() {
  #ifdef MAP_LIGHT_VERTEX
    vec4 light = vMapLight;
    #ifdef MAP_LIGHT_SOURCE
      if (lightmapped) {
        vec4 baked = vec4(texture2D(irradianceMap, vLightmapUv).rgb, 1.0 - dot(texture2D(shadowMap, vLightmapUv), sunShadowMask));
        // The baker leaves what no player sees unlit. Where the lightmap is MAP_UNBAKED_BELOW of the probe
        // irradiance or darker, the probes' irradiance lights the surface; from MAP_BAKED_FROM on the lightmap stays
        // as it is. The share of the sun stays the lightmap's: the probes are too coarse to place a shadow. The
        // extractor lights the 3D skybox's vertices by the same rule.
        float probes = max(max(vMapLight.r, vMapLight.g), vMapLight.b);
        float unbaked = probes > 0.0
          ? 1.0 - smoothstep(MAP_UNBAKED_BELOW, MAP_BAKED_FROM, max(max(baked.r, baked.g), baked.b) / probes)
          : 0.0;
        light = vec4(mix(baked.rgb, vMapLight.rgb, unbaked), baked.a);
      }
    #endif
    return light;
  #else
    return vec4(1.0, 1.0, 1.0, 0.0);
  #endif
}

/* How much of a light arriving along \`toward\` a surface facing \`normal\` takes in front, and how much a
   transmissive one lets through from behind (VRF CalculateShading, and AddTransmissiveLight with
   F_TRANSMISSIVE_BACKFACE_NDOTL, which reverses the normal). */
vec2 mapFacing(vec3 normal, vec3 toward) {
  float facing = dot(normal, toward);
  return vec2(max(facing, 0.0), max(-facing, 0.0));
}

#ifdef MAP_LIGHTS
  /* The baked shadows of the four channels lights read theirs from, one where shadowed. */
  vec4 mapBakedShadows() {
    #if defined(MAP_LIGHT_SOURCE)
      return lightmapped ? texture2D(shadowMap, vLightmapUv) : vMapShadows;
    #else
      return vec4(0.0);
    #endif
  }

  /* smoothstep, which GLSL leaves undefined for falling edges. */
  float mapFade(float from, float to, float x) {
    float t = clamp((x - from) / (to - from), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
  }

  /* VRF GetBarnLightSoftEdge: the frustum's edge, a rectangle or a superellipse. */
  float mapLightEdge(vec2 ndc, vec3 edge) {
    vec2 a = abs(ndc);
    if (edge.z == 0.0) {
      return (edge.x < 1.0 ? mapFade(1.0, edge.x, a.x) : 1.0) * (edge.y < 1.0 ? mapFade(1.0, edge.y, a.y) : 1.0);
    }
    float p = 2.0 / edge.z;
    float np = -0.5 * edge.z;
    float inner = edge.x * edge.y * pow(max(pow(max(edge.y * a.x, 1e-9), p) + pow(max(edge.x * a.y, 1e-9), p), 1.175e-38), np);
    float outer = pow(max(pow(max(a.x, 1e-9), p) + pow(max(a.y, 1e-9), p), 1.175e-38), np);
    return inner < outer ? mapFade(outer, inner, 1.0) : float(outer > 1.0);
  }

  /* The lights reaching Source point \`p\` on a surface facing Source \`normal\` (VRF CalculateBarnLighting, diffuse),
     in front, and adding to \`behind\` from behind. */
  vec3 mapLights(vec3 p, vec3 normal, inout vec3 behind) {
    vec3 sum = vec3(0.0);
    ivec3 cell = ivec3(floor((p - lightGridOrigin) / lightGridStep));
    if (any(lessThan(cell, ivec3(0))) || any(greaterThanEqual(cell, lightGridSize))) return sum;
    vec4 baked = mapBakedShadows();
    vec4 point = vec4(p, 1.0);
    int row = cell.y + cell.z * lightGridSize.y;
    // Bound by a uniform: a constant bound would be unrolled, which costs every lit program link time.
    for (int k = 0; k < lightCellCapacity; k++) {
      int light = int(texelFetch(lightCells, ivec2(cell.x * lightCellCapacity + k, row), 0).r) - 1;
      if (light < 0) break;
      #define MAP_LIGHT_ROW(i) texelFetch(lightData, ivec2(i, light), 0)
      vec4 clip = vec4(dot(MAP_LIGHT_ROW(0), point), dot(MAP_LIGHT_ROW(1), point), dot(MAP_LIGHT_ROW(2), point), dot(MAP_LIGHT_ROW(3), point));
      vec3 ndc = clip.xyz / clip.w;
      if (ndc.z <= 0.0 || any(lessThanEqual(ndc.xy, vec2(-1.0))) || any(greaterThanEqual(ndc, vec3(1.0)))) continue;
      vec3 box = vec3(dot(MAP_LIGHT_ROW(4), point), dot(MAP_LIGHT_ROW(5), point), dot(MAP_LIGHT_ROW(6), point));
      if (any(greaterThan(abs(box), vec3(1.0)))) continue;
      float visibility = clamp(1.0 - dot(baked, MAP_LIGHT_ROW(13)), 0.0, 1.0);
      vec4 position = MAP_LIGHT_ROW(7);
      vec4 fades = MAP_LIGHT_ROW(9);
      vec4 angle = MAP_LIGHT_ROW(10);
      vec4 forward = MAP_LIGHT_ROW(11);
      float attenuation = 1.0;
      if (fades.z > 0.0) attenuation = smoothstep(0.0, 1.0, ndc.z * fades.z);
      if (fades.w > 0.0) attenuation *= smoothstep(0.0, 1.0, (1.0 - ndc.z) * fades.w);
      vec3 toward = position.xyz;
      if (position.w > 0.0) {
        vec3 toLight = position.xyz - p;
        float reach = length(toLight);
        // Toward the nearest point of the luminaire's segment, if it has one.
        vec3 segment = MAP_LIGHT_ROW(12).xyz;
        vec3 closest = toLight;
        if (dot(segment, segment) > 0.0) {
          vec3 start = toLight - segment;
          vec3 span = 2.0 * segment;
          float along = dot(-start, span);
          closest = along <= 0.0 ? start : start + span * min(1.0, along / dot(span, span));
        }
        attenuation *= smoothstep(0.0, 1.0, fades.x + fades.y * reach)
          * clamp(angle.x + angle.y * dot(forward.xyz, normalize(closest)), 0.0, 1.0)
          * position.w / max(reach * reach, position.w);
        toward = toLight / reach;
      }
      #undef MAP_LIGHT_ROW
      vec3 arriving = texelFetch(lightData, ivec2(8, light), 0).rgb * visibility * attenuation * mapLightEdge(ndc.xy, vec3(angle.zw, forward.w));
      vec2 facing = mapFacing(normal, toward);
      sum += arriving * facing.x;
      behind += arriving * facing.y;
    }
    return sum;
  }
#endif

/* The direct light on a surface facing world space \`normal\`: the sun, and the lights at the fragment's Source point;
   in front, and in \`behind\` what arrives from behind. Unread, the compiler drops the light from behind. */
vec3 mapDirect(vec3 normal, float sunShare, out vec3 behind) {
  vec2 sunFacing = mapFacing(normal, sunDirection) * sunShare;
  vec3 direct = sunColor * sunFacing.x;
  behind = sunColor * sunFacing.y;
  #ifdef MAP_LIGHTS
    // The 3D skybox, out of the lights' reach, has no cells: its light stays the sun's alone.
    if (lightGridSize.x > 0) direct += mapLights(vSourcePosition, sourceVector(normal), behind);
  #endif
  return direct;
}`;

/** Texels of one light in the light data texture, a row each (map_scene/lighting.rs Light). */
const LIGHT_TEXELS = 14;
/** Cells along the longest side of the lights' grid. */
const LIGHT_GRID_CELLS = 32;

/** Which light streams a batch carries; `lights` are the pass's. */
export function lightDefines({ lightmapUvs, light, shadows }: MapBatch, lights: Defines): Defines {
  if (light === null) return {};
  return {
    MAP_LIGHT_VERTEX: '',
    ...(lightmapUvs === null && shadows === null ? {} : { MAP_LIGHT_SOURCE: '' }),
    ...lights,
  };
}

/** The stream behind `mapLightSource`, absent where the batch has neither. */
export function lightSource({ lightmapUvs, shadows }: MapBatch): BufferAttribute | null {
  if (lightmapUvs !== null) return new BufferAttribute(lightmapUvs, 2, true);
  return shadows === null ? null : new BufferAttribute(shadows, 4, true);
}

/** The lights of a scene: their data, the grid of cells that finds them, and the define that shades them. */
export interface SceneLights {
  readonly defines: Defines;
  readonly uniforms: Uniforms;
  readonly textures: readonly Texture[];
}

function dataTexture(data: Float32Array, width: number, height: number, format: typeof RedFormat | typeof RGBAFormat): Texture {
  const texture = new DataTexture(data, width, height, format, FloatType);
  texture.minFilter = texture.magFilter = NearestFilter;
  texture.generateMipmaps = false;
  texture.needsUpdate = true;
  return texture;
}

/** The shadow channel mask of a light: one-hot, or zero when it has no baked shadows. */
function channelMask(channel: number | null): number[] {
  return [0, 1, 2, 3].map((index) => Number(index === channel));
}

/**
 * The lights on a grid of at most LIGHT_GRID_CELLS cells a side over their reach; each cell lists the lights whose
 * reach meets it, and the longest list sets lightCellCapacity, the loop's bound. Null without lights.
 */
export function createSceneLights(lights: readonly MapLight[]): SceneLights | null {
  if (lights.length === 0) return null;
  const data = new Float32Array(lights.length * LIGHT_TEXELS * 4);
  lights.forEach((light, index) => {
    const texels = [
      ...light.frustum, ...light.bounds, light.position,
      [...light.color, 0], [...light.distanceFade, ...light.skirt], [...light.angleFade, light.edge[0], light.edge[1]],
      [...light.forward, light.edge[2]], [...light.segment, 0], channelMask(light.channel),
    ];
    data.set(texels.flat(), index * LIGHT_TEXELS * 4);
  });
  const low = [0, 1, 2].map((axis) => Math.min(...lights.map(({ reach }) => reach[0][axis]!)));
  const high = [0, 1, 2].map((axis) => Math.max(...lights.map(({ reach }) => reach[1][axis]!)));
  const side = Math.max(...high.map((value, axis) => value - low[axis]!), 1) / LIGHT_GRID_CELLS;
  const size = high.map((value, axis) => Math.max(1, Math.ceil((value - low[axis]!) / side)));
  const [nx, ny, nz] = size as [number, number, number];
  const cells: number[][] = Array.from({ length: nx * ny * nz }, () => []);
  const cell = (value: number, axis: number) => Math.min(size[axis]! - 1, Math.max(0, Math.floor((value - low[axis]!) / side)));
  lights.forEach(({ reach }, index) => {
    const [x0, y0, z0] = [0, 1, 2].map((axis) => cell(reach[0][axis]!, axis)) as [number, number, number];
    const [x1, y1, z1] = [0, 1, 2].map((axis) => cell(reach[1][axis]!, axis)) as [number, number, number];
    for (let z = z0; z <= z1; z += 1) for (let y = y0; y <= y1; y += 1) for (let x = x0; x <= x1; x += 1) cells[x + nx * (y + ny * z)]!.push(index + 1);
  });
  const capacity = Math.max(...cells.map((list) => list.length));
  const lists = new Float32Array(nx * capacity * ny * nz);
  cells.forEach((list, at) => lists.set(list, at * capacity));
  const textures = [dataTexture(data, LIGHT_TEXELS, lights.length, RGBAFormat), dataTexture(lists, nx * capacity, ny * nz, RedFormat)];
  return {
    defines: { MAP_LIGHTS: '' },
    uniforms: {
      lightData: { value: textures[0] },
      lightCells: { value: textures[1] },
      lightCellCapacity: { value: capacity },
      lightGridOrigin: { value: new Vector3(...low) },
      lightGridStep: { value: new Vector3(side, side, side) },
      lightGridSize: { value: size },
    },
    textures,
  };
}

/**
 * The lights of the map shade none of its 3D skybox, which shares its programs: the skybox's grid has no cells.
 */
export function unreachedLights({ uniforms }: SceneLights): Uniforms {
  return { ...uniforms, lightGridSize: { value: [0, 0, 0] } };
}

/**
 * The atlas, clamped: a lightmap pulls in no neighbouring chart. Without one a batch with baked shadows still shares
 * the lightmap's program, whose samplers take `standIn`.
 */
export function lightmapUniforms(
  lightmap: MapLighting['lightmap'], texture: (index: number, srgb: boolean, wrap: 'clamp') => Texture, standIn: Texture,
): Uniforms {
  return lightmap === null ? {
    irradianceMap: { value: standIn },
    shadowMap: { value: standIn },
    sunShadowMask: { value: new Vector4() },
    lightmapScale: { value: [1, 1] },
  } : {
    irradianceMap: { value: texture(lightmap.irradiance, false, 'clamp') },
    shadowMap: { value: texture(lightmap.shadow, false, 'clamp') },
    sunShadowMask: { value: new Vector4(...channelMask(lightmap.sunChannel)) },
    lightmapScale: { value: lightmap.uvScale },
  };
}

/** The sun of one pass, turned into world space. */
export function sunUniforms(direction: Triple, color: Triple): Uniforms {
  return {
    sunDirection: { value: new Vector3(...sourcePoint(direction)) },
    sunColor: { value: color },
  };
}
