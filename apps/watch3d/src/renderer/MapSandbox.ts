import {
  AdditiveBlending, Box3, ClampToEdgeWrapping, Color, CustomBlending, DataTexture, DataUtils, DoubleSide, DstColorFactor,
  EquirectangularReflectionMapping, Group, HalfFloatType, LinearFilter, LinearMipmapLinearFilter, LoadingManager, Mesh,
  MeshDepthMaterial, MeshStandardMaterial, MultiplyBlending, RGBAFormat, RGBADepthPacking,
  RepeatWrapping, ShaderChunk, SrcColorFactor, SRGBColorSpace, Texture, TextureLoader, Vector2, Vector3, Vector4,
  type WebGLProgramParametersWithUniforms,
} from 'three';
import { RoundedBoxGeometry } from 'three/addons/geometries/RoundedBoxGeometry.js';
import { GLTFLoader, type GLTF } from 'three/addons/loaders/GLTFLoader.js';
import { MeshoptDecoder } from 'three/addons/libs/meshopt_decoder.module.js';
import type { MapLighting, MapLoadProgress, MapManifest, MapManifestEntry, RenderQuality, Vec3Tuple } from '../types/sandbox';
import { MapEffects, type Water, waterShader, waterUniforms } from './MapEffects';
import { TIERS, TRANSLUCENT_LAYER } from './quality';
import { MAP_WIDTH, MapTransform } from './coords';
import { disposeTree, materialsOf } from './resources';
import { createPlaceholder } from './tabletop';

type MapEntry = MapManifestEntry & { coordSystem?: string };

interface DioramaUniforms {
  uRoofCut: { value: number };
  uRoofZ: { value: number };
  uDefaultRoofZ: { value: number };
  uWallCapZ: { value: number };
  uFloorMinZ: { value: number };
  uBackfaceBase: { value: Color };
  uHasNavMask: { value: number };
  uNavMask: { value: Texture };
  uNavBoundsXY: { value: Vector4 };
  uNavRangeZ: { value: Vector2 };
  uClipBoxXY: { value: Vector4 };
  uCamSourcePos: { value: Vector3 };
}

const FALLBACK_NAV_MASK = (() => {
  const tex = new DataTexture(new Uint8Array([0, 0, 0, 255]), 1, 1, RGBAFormat);
  tex.flipY = false;
  tex.needsUpdate = true;
  return tex;
})();

const MAP_CACHE_NAME = 'watch3d-maps-v1';

let mapCachePromise: Promise<Cache | undefined> | undefined;
function openMapCache(): Promise<Cache | undefined> {
  if (!mapCachePromise) {
    mapCachePromise = typeof caches !== 'undefined'
      ? caches.open(MAP_CACHE_NAME).catch(() => undefined)
      : Promise.resolve(undefined);
  }
  return mapCachePromise;
}

async function fetchCachedBuffer(
  url: string,
  signal: AbortSignal,
  onDelta?: (deltaBytes: number) => void,
  contentType = 'application/octet-stream',
): Promise<ArrayBuffer> {
  const cache = await openMapCache();
  signal.throwIfAborted();
  if (cache) {
    try {
      const hit = await cache.match(url);
      if (hit && hit.ok) {
        const buf = await hit.arrayBuffer();
        signal.throwIfAborted();
        if (buf.byteLength > 0) {
          onDelta?.(buf.byteLength);
          return buf;
        }
      }
    } catch {
      // Ignore cache read errors and fall through to network.
    }
  }
  const buf = await fetchBufferWithProgress(url, signal, onDelta ?? (() => {}));
  if (cache && buf.byteLength > 0) {
    void cache.put(
      url,
      new Response(buf.slice(0), {
        headers: { 'Content-Type': contentType, 'Cache-Control': 'public, max-age=31536000, immutable' },
      }),
    ).catch(() => {});
  }
  return buf;
}

async function loadNavMask(url: string, signal: AbortSignal): Promise<Texture | undefined> {
  try {
    const buf = await fetchCachedBuffer(url, signal, undefined, 'image/png');
    signal.throwIfAborted();
    const objUrl = URL.createObjectURL(new Blob([buf], { type: 'image/png' }));
    try {
      const tex = await new TextureLoader().loadAsync(objUrl);
      tex.flipY = false;
      tex.wrapS = ClampToEdgeWrapping;
      tex.wrapT = ClampToEdgeWrapping;
      tex.minFilter = LinearFilter;
      tex.magFilter = LinearFilter;
      tex.generateMipmaps = false;
      tex.needsUpdate = true;
      return tex;
    } finally {
      URL.revokeObjectURL(objUrl);
    }
  } catch {
    return undefined;
  }
}

const MAP_ASSET_BASE = (import.meta.env.VITE_MAP_ASSET_BASE_URL || '').replace(/\/$/, '');

function resolveMapAssetUrl(pathOrUrl: string): string {
  if (/^https?:\/\//i.test(pathOrUrl)) return pathOrUrl;
  const normalized = pathOrUrl.startsWith('/') ? pathOrUrl : `/${pathOrUrl}`;
  return MAP_ASSET_BASE ? `${MAP_ASSET_BASE}${normalized}` : normalized;
}

async function lookupMap(id: string, signal: AbortSignal): Promise<MapEntry | undefined> {
  const response = await fetch(resolveMapAssetUrl('/maps/manifest.json'), { signal });
  if (!response.ok) return;
  const manifest: Partial<MapManifest> = await response.json();
  const entry = manifest.maps?.find((map) => map.id === id);
  if (entry) {
    return {
      ...entry,
      glbUrl: resolveMapAssetUrl(entry.glbUrl),
      navMaskUrl: entry.navMaskUrl ? resolveMapAssetUrl(entry.navMaskUrl) : undefined,
      coordSystem: manifest.coordSystem,
    };
  }
}

function boxFromTuplePair(min?: Vec3Tuple, max?: Vec3Tuple): Box3 | undefined {
  if (!min || !max) return;
  if (
    max[0] > min[0]
    && max[1] > min[1]
    && Number.isFinite(min[2])
    && Number.isFinite(max[2])
  ) {
    return new Box3(new Vector3(min[0], min[1], min[2]), new Vector3(max[0], max[1], max[2]));
  }
}

function previewTransform(entry?: MapEntry) {
  const box = boxFromTuplePair(entry?.boundsMin, entry?.boundsMax)
    ?? boxFromTuplePair(entry?.playableBoundsMin, entry?.playableBoundsMax);
  if (box) {
    return new MapTransform(box, entry?.coordSystem !== 'three-yup');
  }
  return new MapTransform(new Box3(new Vector3(-3072, -3072, -128), new Vector3(3072, 3072, 640)), true);
}

const PLAYABLE_FIT_PAD = 320;

function fitMap(gltf: GLTF, entry?: MapEntry) {
  const fullBounds = new Box3().setFromObject(gltf.scene);
  const size = fullBounds.getSize(new Vector3());
  const coords: unknown = entry?.coordSystem ?? gltf.scene.userData.coordSystem
    ?? gltf.userData.coordSystem ?? gltf.asset.extras?.coordSystem;
  // Untagged exports may already be Y-up. A level's thin axis distinguishes the two.
  const zUp = coords == null ? size.z < size.y : coords === 'source2-zup';
  // Fit the tabletop to the playable arena (+ architectural border) rather than distant skybox trees.
  const playable = zUp ? boxFromTuplePair(entry?.playableBoundsMin, entry?.playableBoundsMax) : undefined;
  const fitBounds = playable
    ? new Box3(
      new Vector3(playable.min.x - PLAYABLE_FIT_PAD, playable.min.y - PLAYABLE_FIT_PAD, Math.min(playable.min.z, fullBounds.min.z)),
      new Vector3(playable.max.x + PLAYABLE_FIT_PAD, playable.max.y + PLAYABLE_FIT_PAD, Math.max(playable.max.z, fullBounds.max.z)),
    )
    : fullBounds;
  // Raw source2-zup vertices already use the same units as a SandboxFrame.
  return new MapTransform(fitBounds, zUp, 1);
}

function backfaceColor(light?: MapLighting): Color {
  const [r, g, b] = light?.groundColor ?? [0.22, 0.21, 0.2];
  return new Color(
    0.045 + Math.min(r, 0.6) * 0.09,
    0.046 + Math.min(g, 0.6) * 0.085,
    0.05 + Math.min(b, 0.6) * 0.08,
  );
}

interface Environment {
  bufferView: number;
  size: number;
  yaw: number;
  probe?: boolean;
}

interface Surface {
  alpha: string;
  overlay: boolean;
  order: number;
  noShadow: boolean;
  mode: 'base' | 'paint' | 'decal' | 'decalMul' | 'glass';
  glass: [number, number] | null;
  water: Water | null;
  generic: boolean;
  lightmap: boolean;
  vertexLight: boolean;
  metalAlpha: boolean;
  unlit: boolean;
  specular: [boolean, boolean];
  layer: number | null;
  third: number | null;
  tones: number[][];
}

// Reproject the Source Z-up capture once, then let Three prefilter it for roughness-dependent IBL.
function environmentMap({ size, probe, yaw }: Environment, buffer: ArrayBuffer) {
  const cube = new Float32Array(buffer);
  const packed = new Uint32Array(buffer);
  const texel = (v: number) => Math.min(size - 1, Math.floor((v * 0.5 + 0.5) * size));
  const width = 512, height = 256;
  const data = new Uint16Array(width * height * 4);
  for (let row = 0; row < height; row++) {
    const latitude = Math.PI * ((row + 0.5) / height - 0.5);
    const z = Math.sin(latitude), radius = Math.cos(latitude);
    for (let col = 0; col < width; col++) {
      const angle = ((col + 0.5) / width - 0.5) * Math.PI * 2 + yaw;
      const x = radius * Math.cos(angle), y = -radius * Math.sin(angle);
      const dst = (row * width + col) * 4;
      if (probe) {
        // map_full.octahedron_uv leaves a one-eighth border on each edge.
        const sum = Math.abs(x) + Math.abs(y) + Math.abs(z);
        const u = z < 0 ? (1 - Math.abs(y) / sum) * Math.sign(x) : x / sum;
        const v = z < 0 ? (1 - Math.abs(x) / sum) * Math.sign(y) : y / sum;
        const word = packed[texel(v * 0.75) * size + texel(u * 0.75)];
        const scale = 2 ** ((word >>> 27) - 24);
        for (let c = 0; c < 3; c++) data[dst + c] = DataUtils.toHalfFloat(((word >>> (c * 9)) & 511) * scale);
      } else {
        const major = Math.max(Math.abs(x), Math.abs(y), Math.abs(z));
        const [face, u, v] = major === Math.abs(x) ? [x > 0 ? 0 : 1, x > 0 ? -z : z, -y]
          : major === Math.abs(y) ? [y > 0 ? 2 : 3, x, y > 0 ? z : -z] : [z > 0 ? 4 : 5, z > 0 ? x : -x, -y];
        const src = ((face * size + texel(v / major)) * size + texel(u / major)) * 4;
        for (let c = 0; c < 3; c++) data[dst + c] = DataUtils.toHalfFloat(Math.min(65504, cube[src + c]));
      }
      data[dst + 3] = 0x3c00;
    }
  }
  const map = new DataTexture(data, width, height, RGBAFormat, HalfFloatType);
  map.mapping = EquirectangularReflectionMapping;
  map.generateMipmaps = true;
  map.minFilter = LinearMipmapLinearFilter;
  map.magFilter = LinearFilter;
  map.needsUpdate = true;
  return map;
}

function cutRoof(shader: WebGLProgramParametersWithUniforms, uniforms: DioramaUniforms) {
  Object.assign(shader.uniforms, uniforms);
  shader.vertexShader = 'varying vec3 vSourcePos;\n' + shader.vertexShader.replace(
    '#include <begin_vertex>', '#include <begin_vertex>\n vSourcePos = position;',
  );
  shader.fragmentShader = `varying vec3 vSourcePos;
    uniform float uRoofCut, uRoofZ, uDefaultRoofZ, uWallCapZ, uFloorMinZ, uHasNavMask;
    uniform vec3 uBackfaceBase, uCamSourcePos;
    uniform sampler2D uNavMask;
    uniform vec4 uNavBoundsXY, uClipBoxXY;
    uniform vec2 uNavRangeZ;

    vec4 sampleNavAt(vec2 xy) {
      vec2 uv = (xy - uNavBoundsXY.xy) * uNavBoundsXY.zw;
      if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) return vec4(0.0);
      return texture2D(uNavMask, uv);
    }
  ` + shader.fragmentShader.replace('#include <clipping_planes_fragment>', `
    #include <clipping_planes_fragment>
    if (uRoofCut > 0.5) {
      // Derivatives alone point toward the camera, including on ceiling backs.
      vec3 face = normalize(cross(dFdx(vSourcePos), dFdy(vSourcePos))) * (gl_FrontFacing ? 1.0 : -1.0);
      if (uHasNavMask > 0.5) {
        // Trim far-outside floating skybox walls cleanly to the architectural diorama footprint.
        if (vSourcePos.x < uClipBoxXY.x || vSourcePos.x > uClipBoxXY.z
          || vSourcePos.y < uClipBoxXY.y || vSourcePos.y > uClipBoxXY.w) discard;
        float roofOffset = uRoofZ - uDefaultRoofZ;
        vec4 nav = sampleNavAt(vSourcePos.xy);
        bool playable = nav.r > 0.65;
        if (playable) {
          float normLo = clamp(nav.g / max(nav.r, 0.001), 0.0, 1.0);
          float normHi = clamp(nav.b / max(nav.r, 0.001), 0.0, 1.0);
          float floorLo = uNavRangeZ.x + normLo * uNavRangeZ.y;
          float floorHi = uNavRangeZ.x + normHi * uNavRangeZ.y;
          float localFloor = (vSourcePos.z > floorLo + 135.0 && floorHi > floorLo + 96.0) ? floorHi : floorLo;
          float cutZ = localFloor + 124.0 + roofOffset;
          // Only slice horizontal ceilings and roofs above playable interiors;
          // preserve vertical walls, arches, doorways, and trees unbroken.
          if ((face.z < -0.5 && vSourcePos.z > localFloor + 64.0)
            || (face.z > 0.5 && vSourcePos.z > cutZ)) discard;
        } else if (nav.r < 0.25) {
          // Non-playable buildings keep their full roofs 100% solid and unbroken.
          // Only slice camera-facing upper exterior walls directly blocking an interior room.
          vec2 toCamXY = uCamSourcePos.xy - vSourcePos.xy;
          float camDist = length(toCamXY);
          vec2 viewDirXY = camDist > 1.0 ? toCamXY / camDist : vec2(0.0, 1.0);
          vec4 behind = sampleNavAt(vSourcePos.xy - viewDirXY * 34.0);
          if (behind.r > 0.72 && abs(face.z) < 0.2 && dot(face.xy, viewDirXY) > 0.55) {
            float bNormLo = clamp(behind.g / max(behind.r, 0.001), 0.0, 1.0);
            float bNormHi = clamp(behind.b / max(behind.r, 0.001), 0.0, 1.0);
            float bLo = uNavRangeZ.x + bNormLo * uNavRangeZ.y;
            float bHi = uNavRangeZ.x + bNormHi * uNavRangeZ.y;
            float bFloor = (vSourcePos.z > bLo + 135.0 && bHi > bLo + 96.0) ? bHi : bLo;
            float bCutZ = bFloor + 140.0 + roofOffset;
            if (uCamSourcePos.z > bFloor + 110.0 && vSourcePos.z > bCutZ) discard;
          }
        }
      } else {
        if (face.z < -0.55 || (face.z > 0.55 && vSourcePos.z > uRoofZ + 76.0)
          || vSourcePos.z > uWallCapZ) discard;
      }
    }`);
}

const varyings = `
  varying vec4 vLight;
  #ifdef S2_LAYERS
    varying vec4 vLayerUv;
    varying vec2 vPaint;
  #endif
`;

const applyLayers = `
  #ifdef S2_PAINT
    sampledDiffuseColor.rgb = correctTint(sampledDiffuseColor.rgb, 0);
    #ifdef S2_LAYERS
      vec4 upper = texture2D(uLayer, vLayerUv.xy);
      upper.rgb = correctTint(upper.rgb, 3);
      sampledDiffuseColor = mix(sampledDiffuseColor, upper, vPaint.x);
      #ifdef S2_THIRD
        vec4 topLayer = texture2D(uThird, vLayerUv.zw);
        topLayer.rgb = correctTint(topLayer.rgb, 6);
        sampledDiffuseColor = mix(sampledDiffuseColor, topLayer, vPaint.y);
      #endif
    #endif
  #elif defined(S2_LAYERS)
    vec4 decal = texture2D(uLayer, vLayerUv.xy);
    #ifdef S2_DECAL_MUL
      decal.rgb *= sampledDiffuseColor.rgb;
    #endif
    sampledDiffuseColor.rgb = mix(sampledDiffuseColor.rgb, decal.rgb, decal.a);
  #elif defined(S2_GLASS_TINT)
    sampledDiffuseColor.rgb *= texture2D(uLayer, vMapUv).rgb;
  #endif
  diffuseColor *= sampledDiffuseColor;
`;

// E/pi and sun visibility follow the native lightmap -> vertex -> hemisphere order.
const bakedLight = `
  vec4 baked = vLight;
  if (uGeneric) baked.a = 1.0;
  #ifdef USE_LIGHTMAP
    baked = texture2D(lightMap, vLightMapUv);
    baked.rgb *= baked.rgb * 25.0;
    float peak = max(baked.r, max(baked.g, baked.b));
    #if defined(S2_DIRECTIONAL) && defined(USE_NORMALMAP_TANGENTSPACE)
      vec3 dir = texture2D(uDirection, vLightMapUv).rgb;
      vec2 xy = dir.xy * 2.0 - 1.0;
      xy *= 0.99619 / max(0.99619, length(xy));
      float z = sqrt(max(1.0 - dot(xy, xy), 0.007604));
      if (uGeneric) {
        float curvature = length(fwidth(nonPerturbedNormal)) / max(length(fwidth(vSourcePos)), 1e-6);
        float weight = 0.8 * (1.0 - smoothstep(0.01, 0.1, curvature));
        z *= mix(1.0, mix(0.1, 2.0, saturate((1.0 - z) * 1.5)), weight);
      }
      vec3 tangentN = normalize(transpose(tbn) * normal);
      baked.rgb *= mix(max(dot(vec3(xy,z), tangentN), 0.0) / z, 1.0, dir.b);
    #endif
    if (uVertexLight && !uGeneric) {
      float vertexPeak = max(vLight.r, max(vLight.g, vLight.b));
      float covered = smoothstep(1.0/1024.0, 1.0/256.0, peak / max(vertexPeak, 1e-6));
      if (vertexPeak > 0.0) baked.rgb = mix(vLight.rgb, baked.rgb, covered);
    }
  #endif
`;

// Keep Three's shadow lookup and BRDF. The generic pass multiplies baked and runtime
// visibility; environment materials use the darker of the two.
const directLights = ShaderChunk.lights_fragment_begin.replace(
  'getDirectionalLightInfo( directionalLight, directLight );',
  '$&\n directLight.color *= baked.a * smokeVisibility(vSourcePos);',
).replace(/directLight.color \*= (.*getShadow\( directionalShadowMap.*);/, `
  float runtimeSun = $1;
  directLight.color *= uGeneric ? runtimeSun : min(1.0, runtimeSun / max(baked.a, 1e-6));`);

function shadeMap(material: MeshStandardMaterial, surface: Surface, textures: Texture[],
  scene: Group, light: MapLighting, diorama: DioramaUniforms, effects: MapEffects) {
  const { layer, third, glass, alpha, overlay } = surface;
  const layered = layer !== null && !glass;
  const toneRows = new Float32Array(36);
  toneRows.set(surface.tones.flat());
  material.side = DoubleSide;
  if (surface.lightmap) material.lightMap = textures[scene.userData.lightMap];
  if (material.map) material.map.colorSpace = SRGBColorSpace;
  for (const index of [layer, third]) if (index !== null) textures[index].colorSpace = SRGBColorSpace;
  if (material.transparent || overlay) {
    material.depthWrite = false;
    material.forceSinglePass = true;
  }
  if (overlay) {
    material.polygonOffset = true;
    material.polygonOffsetFactor = material.polygonOffsetUnits = -1;
  }
  if (alpha === 'Additive') material.blending = AdditiveBlending;
  if (alpha === 'Multiply') material.blending = MultiplyBlending;
  if (alpha === 'Mod2x') {
    material.blending = CustomBlending;
    material.blendSrc = DstColorFactor;
    material.blendDst = SrcColorFactor;
  }
  const flags = {
    S2_LAYERS: layered, S2_PAINT: surface.mode === 'paint', S2_THIRD: third !== null,
    S2_DECAL_MUL: surface.mode === 'decalMul', S2_GLASS_TINT: !!glass && layer !== null,
    S2_GLASS: !!glass, S2_WATER: !!surface.water,
    S2_METAL: surface.metalAlpha, S2_FILL: !material.transparent && !overlay,
  };
  material.defines ??= {};
  for (const [name, enabled] of Object.entries(flags)) if (enabled) material.defines[name] = 1;
  const unlit = surface.unlit || alpha === 'Multiply' || alpha === 'Mod2x';
  const layerMap = layer !== null ? textures[layer] : null;
  const thirdMap = third !== null ? textures[third] : null;
  material.onBeforeCompile = (shader) => {
    cutRoof(shader, diorama);
    Object.assign(shader.uniforms, effects.uniforms, {
      uSunRoughness: { value: light.sunShadow.min_roughness }, uVertexLight: { value: surface.vertexLight },
      uGeneric: { value: surface.generic }, uUnlit: { value: unlit },
      uLayer: { value: layerMap }, uThird: { value: thirdMap }, uTones: { value: toneRows },
      uGlass: { value: glass }, uSpecular: { value: glass || surface.water ? [1, 1] : surface.specular.map(Number) },
    });
    if (surface.water) Object.assign(shader.uniforms, waterUniforms(surface.water));
    shader.vertexShader = varyings + `
      attribute vec4 _vlight;
      #ifdef S2_LAYERS
        attribute vec4 _layers, _paint;
      #endif
    ` + shader.vertexShader.replace('#include <color_vertex>', `#include <color_vertex>
      vLight = vec4(_vlight.rgb * _vlight.rgb * 25.0, _vlight.a);
      #ifdef S2_LAYERS
        vLayerUv = _layers;
        vPaint = _paint.rg;
      #endif`);
    shader.fragmentShader = varyings + effects.declarations + `
      uniform float uSunRoughness;
      uniform bool uGeneric, uVertexLight, uUnlit;
      uniform vec2 uGlass, uSpecular;
      uniform sampler2D uLayer, uThird, uDirection;
      uniform vec4 uTones[9];
      vec3 correctTint(vec3 rgb, int row) {
        vec4 c = vec4(rgb, 1.0);
        return max(vec3(dot(c,uTones[row]), dot(c,uTones[row+1]), dot(c,uTones[row+2])), vec3(0.0));
      }
    ` + shader.fragmentShader
      .replace('#include <map_fragment>', ShaderChunk.map_fragment.replace('diffuseColor *= sampledDiffuseColor;', applyLayers))
      .replace('#include <roughnessmap_fragment>', `float roughnessFactor = roughness;
        #ifdef USE_NORMALMAP
          roughnessFactor *= texture2D(normalMap, vNormalMapUv).a;
        #endif`)
      .replace('#include <metalnessmap_fragment>', `float metalnessFactor = metalness;
        #ifdef S2_METAL
          metalnessFactor = sampledDiffuseColor.a;
        #endif`)
      .replace('#include <lights_fragment_begin>', `${bakedLight}
        float surfaceRoughness = material.roughness;
        material.roughness = max(surfaceRoughness, uSunRoughness);
        ${directLights}
        material.roughness = surfaceRoughness;`)
      .replace('#include <lights_fragment_maps>', `
        #ifdef USE_LIGHTMAP
          irradiance = PI * baked.rgb;
        #else
          if (uVertexLight) irradiance = PI * baked.rgb;
        #endif
        #ifdef USE_ENVMAP
          radiance = getIBLRadiance(geometryViewDir, geometryNormal, material.roughness);
        #endif`)
      .replace('#include <aomap_fragment>', `
        reflectedLight.directSpecular *= uSpecular.x;
        reflectedLight.indirectSpecular *= uSpecular.y;
        #ifdef USE_AOMAP
          float ao = texture2D(aoMap, vAoMapUv).r;
          reflectedLight.indirectDiffuse *= ao;
          reflectedLight.directSpecular *= ao;
          reflectedLight.indirectSpecular *= ao;
        #endif`)
      .replace('#include <opaque_fragment>', `
        if (uUnlit) outgoingLight = diffuseColor.rgb;
        #ifdef S2_WATER
          ${waterShader}
        #endif
        #ifdef S2_GLASS
          float fresnel = pow(1.0 - saturate(dot(normal, geometryViewDir)), 5.0);
          float coverage = mix(uGlass.x, uGlass.y, saturate(diffuseColor.a));
          diffuseColor.a = mix(max(coverage, 0.045), 1.0, fresnel);
          outgoingLight = totalDiffuse + totalSpecular / diffuseColor.a;
        #endif
        #ifdef S2_FILL
          if (uRoofCut > 0.5 && !gl_FrontFacing) {
            float h = clamp((vSourcePos.z - uFloorMinZ) / 420.0, 0.0, 1.0);
            outgoingLight = uBackfaceBase * mix(0.72, 1.22, h);
          }
        #endif
        #include <opaque_fragment>`);
  };
  material.needsUpdate = true;
}

function buildDioramaBase(transform: MapTransform, entry?: MapEntry): Mesh {
  const pMin = entry?.playableBoundsMin ?? entry?.boundsMin;
  const pMax = entry?.playableBoundsMax ?? entry?.boundsMax;
  const minPt = pMin
    ? transform.source2ToSandbox({ x: pMin[0], y: pMin[1], z: pMin[2] })
    : new Vector3(-MAP_WIDTH / 2, 0.02, -MAP_WIDTH / 2);
  const maxPt = pMax
    ? transform.source2ToSandbox({ x: pMax[0], y: pMax[1], z: pMax[2] })
    : new Vector3(MAP_WIDTH / 2, 0.02, MAP_WIDTH / 2);

  const width = Math.max(4.5, Math.abs(maxPt.x - minPt.x) + PLAYABLE_FIT_PAD * 2 * transform.scale);
  const depth = Math.max(4.5, Math.abs(maxPt.z - minPt.z) + PLAYABLE_FIT_PAD * 2 * transform.scale);
  const cx = (minPt.x + maxPt.x) * 0.5;
  const cz = (minPt.z + maxPt.z) * 0.5;
  const topY = Math.max(0.02, Math.min(minPt.y, maxPt.y) + 0.03);
  const height = Math.max(0.14, topY + 0.08);

  const [gr, gg, gb] = entry?.lighting?.groundColor ?? [0.22, 0.21, 0.2];
  const color = new Color(
    0.075 + Math.min(gr, 0.6) * 0.14,
    0.076 + Math.min(gg, 0.6) * 0.13,
    0.08 + Math.min(gb, 0.6) * 0.12,
  );

  const slab = new Mesh(
    new RoundedBoxGeometry(width, height, depth, 2, 0.045),
    new MeshStandardMaterial({ color, roughness: 0.92, metalness: 0.04 }),
  );
  slab.position.set(cx, topY - height * 0.5, cz);
  slab.receiveShadow = true;
  slab.castShadow = false;
  return slab;
}

interface DetailSlot { index: number; texCoord: number }
interface DetailSlots { normalTexture?: DetailSlot; occlusionTexture?: DetailSlot }
interface View { byteOffset: number; byteLength: number }

function tune(textures: Texture[], anisotropy: number) {
  textures.forEach(texture => {
    if (texture.anisotropy === anisotropy) return;
    texture.anisotropy = anisotropy;
    texture.needsUpdate = true;
  });
}

// Retain only the view directory, not GLTFParser's decoded geometry and buffer caches.
class MapDetail {
  readonly materials = new Map<MeshStandardMaterial, DetailSlots>();
  private readonly url: URL;
  private readonly capture: Environment;
  private readonly environmentView: View;
  private readonly directional: number;
  private readonly views = new Map<number, View>();
  private textures: Texture[] = [];
  private request?: AbortController;
  private anisotropy = 1;

  constructor(gltf: GLTF, slots: DetailSlots[], url: string, private effects: MapEffects) {
    const { images, bufferViews, buffers } = gltf.parser.json;
    this.capture = gltf.scene.userData.environment;
    const env = bufferViews[this.capture.bufferView];
    this.environmentView = env;
    this.url = new URL(buffers[env.buffer].uri, url);
    this.directional = gltf.scene.userData.directional;
    const add = (index: number) => {
      const view = bufferViews[images[index].bufferView];
      if (view.buffer !== env.buffer) throw new Error('Invalid map detail buffer');
      this.views.set(index, view);
    };
    if (this.directional != null) add(this.directional);
    for (const slot of slots) {
      if (slot.normalTexture) add(slot.normalTexture.index);
      if (slot.occlusionTexture) add(slot.occlusionTexture.index);
    }
  }

  async update(quality: RenderQuality, anisotropy: number) {
    this.anisotropy = anisotropy;
    if (quality === 'low') return this.release();
    if (this.textures.length) return tune(this.textures, anisotropy);
    if (this.request) return;
    const request = this.request = new AbortController();
    const { signal } = request;
    const textures: Texture[] = [];
    try {
      const buffer = await fetchCachedBuffer(this.url.href, signal);
      signal.throwIfAborted();
      const images = new Map<number, Texture>();
      const results = await Promise.allSettled(Array.from(this.views, async ([i, view]) => {
        const data = new Uint8Array(buffer, view.byteOffset, view.byteLength);
        const image = await createImageBitmap(new Blob([data], { type: 'image/png' }), {
          colorSpaceConversion: 'none', premultiplyAlpha: 'none',
        });
        const texture = new Texture(image);
        texture.flipY = false;
        if (i === this.directional) texture.minFilter = LinearFilter;
        else texture.wrapS = texture.wrapT = RepeatWrapping;
        texture.needsUpdate = true;
        textures.push(texture);
        images.set(i, texture);
      }));
      signal.throwIfAborted();
      for (const result of results) if (result.status === 'rejected') throw result.reason;
      const { byteOffset, byteLength } = this.environmentView;
      const env = environmentMap(this.capture, buffer.slice(byteOffset, byteOffset + byteLength));
      textures.push(env);
      const channel = (slot?: DetailSlot) => {
        if (!slot) return null;
        const texture = images.get(slot.index)!;
        if (!slot.texCoord) return texture;
        const clone = texture.clone();
        clone.channel = slot.texCoord;
        textures.push(clone);
        return clone;
      };
      this.effects.uniforms.uDirection.value = images.get(this.directional) ?? null;
      this.effects.sky = env;
      for (const [material, slot] of this.materials) {
        material.normalMap = channel(slot.normalTexture);
        material.aoMap = channel(slot.occlusionTexture);
        material.envMap = env;
        if (material.lightMap && this.directional != null) material.defines!.S2_DIRECTIONAL = 1;
        material.needsUpdate = true;
      }
      tune(textures, this.anisotropy);
      this.textures = textures;
    } catch (error) {
      disposeMap([], textures);
      if (!signal.aborted) console.warn('Map detail unavailable', error);
    } finally {
      if (request === this.request) this.request = undefined;
    }
  }

  release() {
    this.request?.abort();
    this.request = undefined;
    if (!this.textures.length) return;
    for (const material of this.materials.keys()) {
      material.normalMap = material.aoMap = material.envMap = null;
      delete material.defines!.S2_DIRECTIONAL;
      material.needsUpdate = true;
    }
    this.effects.uniforms.uDirection.value = this.effects.sky = null;
    disposeMap([], this.textures);
    this.textures = [];
  }
}

function disposeMap(scenes: Group[], textures: Texture[]) {
  // disposeTree handles material slots, but not shader-only textures or custom depth passes.
  const extra = new Set(textures.filter(Boolean));
  const depths = new Set<MeshDepthMaterial>();
  for (const scene of scenes) scene.traverse((node) => {
    if (node.customDepthMaterial instanceof MeshDepthMaterial) depths.add(node.customDepthMaterial);
    for (const material of materialsOf(node)) {
      for (const value of Object.values(material)) if (value instanceof Texture) extra.delete(value);
    }
  });
  for (const depth of depths) depth.dispose();
  for (const texture of extra) {
    if (texture.image instanceof ImageBitmap) texture.image.close();
    texture.dispose();
  }
  disposeTree(...scenes);
}

async function fetchBufferWithProgress(
  url: string,
  signal: AbortSignal,
  onDelta: (delta: number) => void,
): Promise<ArrayBuffer> {
  const response = await fetch(url, { signal });
  if (!response.ok) throw new Error(`HTTP ${response.status} for ${url}`);
  const reader = response.body?.getReader();
  if (!reader) {
    const buf = await response.arrayBuffer();
    onDelta(buf.byteLength);
    return buf;
  }
  const contentLength = Number(response.headers.get('content-length') || 0);
  const chunks: Uint8Array[] = [];
  let received = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    if (value) {
      chunks.push(value);
      received += value.byteLength;
      onDelta(value.byteLength);
    }
  }
  const merged = new Uint8Array(contentLength > received ? received : received);
  let offset = 0;
  for (const chunk of chunks) {
    merged.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return merged.buffer;
}

export class MapSandbox {
  readonly effects = new MapEffects();
  private detail?: MapDetail;
  private quality: RenderQuality = 'high';
  private anisotropy = 1;
  lighting?: MapLighting;
  readonly root = new Group();
  mapTransform = previewTransform();
  private readonly placeholder = createPlaceholder();
  private readonly model = new Group();
  private textures: Texture[] = [];
  private readonly diorama: DioramaUniforms = {
    uRoofCut: { value: 1 },
    uRoofZ: { value: 260 },
    uDefaultRoofZ: { value: 260 },
    uWallCapZ: { value: 480 },
    uFloorMinZ: { value: -200 },
    uBackfaceBase: { value: new Color(0x16171a) },
    uHasNavMask: { value: 0 },
    uNavMask: { value: FALLBACK_NAV_MASK },
    uNavBoundsXY: { value: new Vector4(0, 0, 1, 1) },
    uNavRangeZ: { value: new Vector2(0, 1) },
    uClipBoxXY: { value: new Vector4(-1e6, -1e6, 1e6, 1e6) },
    uCamSourcePos: { value: new Vector3(0, 0, 1000) },
  };
  private navMaskTexture?: Texture;
  private roofEnabled = true;
  private roofZ = 260;
  private scenes: Group[] = [];
  private baseSlab?: Mesh;
  private request?: AbortController;
  private selected?: string;
  private pending?: Promise<void>;

  constructor(private readonly onProgress?: (progress: MapLoadProgress | null) => void) {
    this.model.matrixAutoUpdate = false;
    this.root.add(this.placeholder, this.model);
  }

  setQuality(quality: RenderQuality, maxAnisotropy: number) {
    this.quality = quality;
    this.anisotropy = Math.min(maxAnisotropy, TIERS[quality].anisotropy);
    tune(this.textures, this.anisotropy);
    void this.detail?.update(quality, this.anisotropy);
  }

  setMap(id: string) {
    if (id === this.selected) return this.pending;
    this.clearMap();
    this.selected = id;
    this.mapTransform = previewTransform();
    this.placeholder.visible = true;
    this.request = new AbortController();
    this.pending = this.load(id, this.request.signal);
    return this.pending;
  }

  private async load(id: string, signal: AbortSignal) {
    const emit = (progress: MapLoadProgress | null) => {
      if (!signal.aborted) this.onProgress?.(progress);
    };
    emit({ mapId: id, mapName: id, phase: 'manifest', loadedBytes: 0, totalBytes: 0, percent: 0 });
    const entry = await lookupMap(id, signal).catch(() => undefined);
    if (signal.aborted || !entry) {
      emit(null);
      return;
    }
    const mapName = entry.name || id;
    this.mapTransform = previewTransform(entry);
    const manager = new LoadingManager();
    const abort = () => manager.abort();
    signal.addEventListener('abort', abort);
    const textures: Texture[] = [];
    const slots: DetailSlots[] = [];
    const blobUrls: string[] = [];
    let gltf: GLTF | undefined;
    try {
      const navMaskPromise = entry.navMaskUrl ? loadNavMask(entry.navMaskUrl, signal) : Promise.resolve(undefined);
      const gltfUrl = new URL(entry.glbUrl, window.location.href).href;
      emit({ mapId: id, mapName, phase: 'downloading', loadedBytes: 0, totalBytes: entry.fileSizeBytes || 0, percent: 1 });
      const bytes = await fetchCachedBuffer(gltfUrl, signal, undefined, 'model/gltf+json');
      signal.throwIfAborted();

      // Pre-fetch required geometry/diffuse buffers with real byte-level download progress
      // and persistent Cache API storage (survives reloads without re-downloading).
      const baseDir = new URL('.', gltfUrl);
      let gltfJson: { buffers?: Array<{ uri?: string; byteLength?: number }> } | undefined;
      try {
        gltfJson = JSON.parse(new TextDecoder().decode(bytes));
      } catch {
        gltfJson = undefined;
      }
      const requiredBuffers = (gltfJson?.buffers ?? []).filter(
        (b): b is { uri: string; byteLength: number } =>
          typeof b.uri === 'string' && !b.uri.startsWith('data:') && !b.uri.startsWith('detail.'),
      );
      if (requiredBuffers.length > 0) {
        const totalBytes = requiredBuffers.reduce((sum, b) => sum + (b.byteLength || 0), 0);
        let loadedBytes = 0;
        let lastEmit = 0;
        emit({ mapId: id, mapName, phase: 'downloading', loadedBytes: 0, totalBytes, percent: 1 });
        const urlMap = new Map<string, string>();
        await Promise.all(requiredBuffers.map(async (b) => {
          const absUrl = new URL(b.uri, baseDir).href;
          const buf = await fetchCachedBuffer(absUrl, signal, (delta) => {
            loadedBytes += delta;
            const now = performance.now();
            if (now - lastEmit >= 80 || loadedBytes >= totalBytes) {
              lastEmit = now;
              const percent = totalBytes > 0 ? Math.min(99, Math.round((loadedBytes / totalBytes) * 100)) : 0;
              emit({ mapId: id, mapName, phase: 'downloading', loadedBytes, totalBytes, percent });
            }
          });
          const blobUrl = URL.createObjectURL(new Blob([buf], { type: 'application/octet-stream' }));
          blobUrls.push(blobUrl);
          urlMap.set(absUrl, blobUrl);
          urlMap.set(b.uri, blobUrl);
        }));
        signal.throwIfAborted();
        manager.setURLModifier((url) => urlMap.get(url) ?? urlMap.get(new URL(url, baseDir).href) ?? url);
        emit({ mapId: id, mapName, phase: 'decoding', loadedBytes: totalBytes, totalBytes, percent: 100 });
      }

      const loader = new GLTFLoader(manager).setMeshoptDecoder(MeshoptDecoder);
      loader.register((parser) => ({
        name: 'Watch3DTextures',
        async beforeRoot() {
          // Keep UV channels and material indices, but do not let GLTFLoader request detail.bin.
          const required = new Set<number>([parser.json.scenes[0].extras.lightMap]);
          for (const mat of parser.json.materials) {
            slots.push({ normalTexture: mat.normalTexture, occlusionTexture: mat.occlusionTexture });
            delete mat.normalTexture;
            delete mat.occlusionTexture;
            for (const i of [mat.pbrMetallicRoughness.baseColorTexture?.index, mat.extras.layer, mat.extras.third]) {
              if (i != null) required.add(i);
            }
          }
          const results = await Promise.allSettled(Array.from(required, async i => {
            const texture = await parser.getDependency('texture', i);
            if (!texture) throw new Error(`Missing texture ${i}`);
            textures[i] = texture;
          }));
          signal.throwIfAborted();
          for (const result of results) if (result.status === 'rejected') throw result.reason;
        },
      }));
      gltf = await loader.parseAsync(bytes, baseDir.href);
      signal.throwIfAborted();
      const { scene } = gltf;
      textures[scene.userData.lightMap].channel = 1;
      tune(textures, this.anisotropy);
      const transform = fitMap(gltf, entry);
      const detail = new MapDetail(gltf, slots, gltfUrl, this.effects);
      const depths = new Map<MeshStandardMaterial, MeshDepthMaterial>();
      scene.traverse((node) => {
        if (!(node instanceof Mesh)) return;
        if (!node.geometry.hasAttribute('normal')) node.geometry.computeVertexNormals();
        const material = node.material as MeshStandardMaterial;
        const surface = material.userData as Surface;
        node.renderOrder = surface.order;
        node.receiveShadow = true;
        node.castShadow = !surface.noShadow;
        let depth = depths.get(material);
        if (!depth) {
          shadeMap(material, surface, textures, scene, entry.lighting, this.diorama, this.effects);
          detail.materials.set(material, slots[gltf!.parser.associations.get(material)!.materials!]);
          depth = new MeshDepthMaterial({ depthPacking: RGBADepthPacking, side: DoubleSide,
            map: material.map, alphaTest: material.alphaTest });
          depth.onBeforeCompile = (shader) => cutRoof(shader, this.diorama);
          depths.set(material, depth);
        }
        node.customDepthMaterial = depth;
        if (surface.water) {
          node.layers.set(TRANSLUCENT_LAYER);
          node.castShadow = false;
          this.effects.hasWater = true;
        }
        // Hide baked floating atmospheric mist/fog sheets (e.g. de_ancient's 2917x2023 unlit Additive haze planes)
        // that obscure top-down spectator visibility of players.
        if (surface.alpha === 'Additive' && surface.unlit && !surface.overlay && !surface.water && !surface.glass) {
          node.visible = false;
        }
      });
      this.lighting = entry?.lighting;
      const floorMinZ = entry?.playableBoundsMin?.[2] ?? entry?.boundsMin?.[2] ?? -200;
      const playableMaxZ = entry?.playableBoundsMax?.[2] ?? this.roofZ;
      this.diorama.uFloorMinZ.value = floorMinZ;
      this.diorama.uBackfaceBase.value.copy(backfaceColor(this.lighting));
      this.diorama.uWallCapZ.value = Math.max(this.roofZ, playableMaxZ) + 230;
      this.baseSlab = buildDioramaBase(transform, entry);
      this.textures = textures;
      this.scenes = gltf.scenes;
      this.mapTransform = transform;
      this.model.matrix.copy(transform.mapMatrix);
      this.model.matrixWorldNeedsUpdate = true;
      this.model.add(gltf.scene);

      this.root.add(this.baseSlab);

      const navMask = await navMaskPromise;
      signal.throwIfAborted();
      if (navMask && entry.navMaskBounds) {
        const [minX, minY, maxX, maxY, minZ, maxZ] = entry.navMaskBounds;
        this.navMaskTexture?.dispose();
        this.navMaskTexture = navMask;
        this.diorama.uNavMask.value = navMask;
        this.diorama.uNavBoundsXY.value.set(
          minX,
          minY,
          1 / Math.max(1, maxX - minX),
          1 / Math.max(1, maxY - minY),
        );
        this.diorama.uNavRangeZ.value.set(minZ, Math.max(1, maxZ - minZ));
        const pMin = entry.playableBoundsMin;
        const pMax = entry.playableBoundsMax;
        if (pMin && pMax) {
          this.diorama.uClipBoxXY.value.set(
            pMin[0] - PLAYABLE_FIT_PAD,
            pMin[1] - PLAYABLE_FIT_PAD,
            pMax[0] + PLAYABLE_FIT_PAD,
            pMax[1] + PLAYABLE_FIT_PAD,
          );
        } else {
          this.diorama.uClipBoxXY.value.set(minX, minY, maxX, maxY);
        }
        this.diorama.uHasNavMask.value = 1;
      } else {
        this.diorama.uHasNavMask.value = 0;
        this.diorama.uNavMask.value = FALLBACK_NAV_MASK;
      }
      this.diorama.uDefaultRoofZ.value = entry?.defaultRoofCutZ ?? this.roofZ;

      this.placeholder.visible = false;
      this.setRoofCut(this.roofEnabled, entry?.defaultRoofCutZ ?? this.roofZ);
      this.detail = detail;
      emit(null);
      await detail.update(this.quality, this.anisotropy);
    } catch (error) {
      disposeMap(gltf?.scenes ?? [], textures);
      emit(null);
      if (!signal.aborted) console.warn(`Unable to load map ${id}`, error);
    } finally {
      signal.removeEventListener('abort', abort);
      for (const url of blobUrls) URL.revokeObjectURL(url);
    }
  }

  setCameraPosition(worldPos: Vector3) {
    this.mapTransform.sandboxToSource2(worldPos, this.diorama.uCamSourcePos.value);
  }

  setRoofCut(enabled: boolean, z: number) {
    this.roofEnabled = enabled;
    this.roofZ = z;
    this.diorama.uRoofCut.value = enabled ? 1 : 0;
    this.diorama.uRoofZ.value = z;
    this.diorama.uWallCapZ.value = z + 230;
  }

  private clearMap() {
    this.lighting = undefined;
    this.request?.abort();
    this.detail?.release();
    this.detail = undefined;
    this.effects.hasWater = false;
    this.navMaskTexture?.dispose();
    this.navMaskTexture = undefined;
    this.diorama.uHasNavMask.value = 0;
    this.diorama.uNavMask.value = FALLBACK_NAV_MASK;
    disposeMap(this.scenes, this.textures);
    this.textures = [];
    this.scenes = [];
    if (this.baseSlab) {
      this.root.remove(this.baseSlab);
      disposeTree(this.baseSlab);
      this.baseSlab = undefined;
    }
  }

  dispose() {
    this.clearMap();
    this.effects.dispose();
    disposeTree(this.root);
  }
}
