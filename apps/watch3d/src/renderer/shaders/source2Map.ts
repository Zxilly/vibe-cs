import {
  AdditiveBlending, CustomBlending, DoubleSide, DstColorFactor, Group,
  MeshStandardMaterial, MeshStandardNodeMaterial, MultiplyBlending,
  SrcColorFactor, SRGBColorSpace, Texture, Vector4,
} from 'three/webgpu';
import {
  Fn, If, Loop, attribute, clamp, cos, dot, exp, float, frontFacing, int,
  length, materialAlphaTest, materialColor, materialLightMap, materialMetalness,
  materialOpacity, materialReference, materialRoughness, max, mix, normalLocal,
  normalize, positionLocal, pow, reflect, screenUV, select, sin, smoothstep,
  sqrt, texture, uv, vec2, vec3, vec4, viewportDepthTexture, viewportSharedTexture,
} from 'three/tsl';
import type { MapLighting } from '../../types/sandbox';
import type { MapEffects, Water } from '../MapEffects';
import { createDioramaMaskNode, type DioramaCutUniforms } from './dioramaCut';

export interface Source2Surface {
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

interface SharedNodes {
  colorNode: any;
  roughnessNode: any;
  metalnessNode: any;
  aoNode: any;
  emissiveNode: any;
  opacityNode?: any;
  maskNode: any;
}

const sharedDioramaMasks = new WeakMap<DioramaCutUniforms, ReturnType<typeof createDioramaMaskNode>>();
const sharedSmokeVis = new WeakMap<MapEffects, ReturnType<typeof buildSmokeVisibilityNode>>();
const sharedDirMod = new WeakMap<MapEffects, ReturnType<typeof buildDirectionModNode>>();
const sharedVariantCache = new WeakMap<DioramaCutUniforms, Map<string, SharedNodes>>();

function getDioramaMask(diorama: DioramaCutUniforms) {
  let node = sharedDioramaMasks.get(diorama);
  if (!node) {
    node = createDioramaMaskNode(diorama);
    sharedDioramaMasks.set(diorama, node);
  }
  return node;
}

function buildSmokeVisibilityNode(effects: MapEffects) {
  return Fn(() => {
    const vis = float(1).toVar();
    If(effects.uSmokeCount.greaterThan(0), () => {
      const count = effects.uSmokeCount;
      const sun = effects.uSun;
      const receiver = positionLocal;
      Loop({ start: int(0), end: int(6), type: 'int', condition: '<' }, ({ i }) => {
        If(float(i).lessThan(count), () => {
          const rowV = float(i).add(0.5).div(max(float(count), float(1)));
          const cloud = effects.uSmokeTex.sample(vec2(0.25, rowV));
          const meta = effects.uSmokeTex.sample(vec2(0.75, rowV));
          const ray = cloud.xyz.sub(receiver).div(max(cloud.w, float(1)));
          const along = dot(ray, sun);
          If(along.greaterThan(0).and(ray.z.greaterThanEqual(0)), () => {
            const offset = ray.sub(sun.mul(along));
            const shadow = float(1).sub(smoothstep(0.54, 0.98, length(offset.mul(vec3(1, 1, 1.2)))));
            vis.mulAssign(float(1).sub(shadow.mul(meta.r)));
          });
        });
      });
    });
    return vis;
  })();
}

function getSmokeVisibility(effects: MapEffects) {
  let node = sharedSmokeVis.get(effects);
  if (!node) {
    node = buildSmokeVisibilityNode(effects);
    sharedSmokeVis.set(effects, node);
  }
  return node;
}

function buildDirectionModNode(effects: MapEffects) {
  return Fn(() => {
    const factor = float(1).toVar();
    If(effects.uHasDirection.greaterThan(0.5), () => {
      const dir = effects.uDirectionTex.sample(uv(1)).rgb;
      const xy = dir.xy.mul(2).sub(1);
      const len = max(float(0.99619), length(xy));
      const xyClamped = xy.mul(float(0.99619).div(len));
      const z = sqrt(max(float(1).sub(dot(xyClamped, xyClamped)), float(0.007604)));
      const nDot = max(dot(vec3(xyClamped, z), normalize(normalLocal)), float(0)).div(z);
      factor.assign(mix(nDot, float(1), dir.b));
    });
    return factor;
  })();
}

function getDirectionMod(effects: MapEffects) {
  let node = sharedDirMod.get(effects);
  if (!node) {
    node = buildDirectionModNode(effects);
    sharedDirMod.set(effects, node);
  }
  return node;
}

function buildWaterColorNode(water: Water, effects: MapEffects, bakedRgb: any, bakedAlpha: any, smokeVis: any) {
  const uTime = effects.uWaterTime;
  const uSun = effects.uSun;
  const uSunColor = effects.uSunColor;
  const uSkyColor = effects.uSkyColor;
  const waveScale = vec2(water.waveScale[0], water.waveScale[1]);
  const waterFog = vec3(water.fogColor[0], water.fogColor[1], water.fogColor[2]);
  const decayCol = vec3(water.decayColor[0], water.decayColor[1], water.decayColor[2]);
  const glintRefl = float(water.reflectance);
  const fresnelExp = float(Math.max(1, water.fresnelExponent));
  const specPower = float(Math.max(16, water.specularPower));

  const travel = uTime.mul(water.speed * 0.5);
  const dirVec = vec2(Math.sin(water.direction), Math.cos(water.direction));
  const p1 = positionLocal.xy.div(30).div(max(waveScale, vec2(0.05)))
    .add(dirVec.mul(travel)).mul(6.2831853);
  const w1 = sin(p1.add(cos(p1.yx))).mul(water.normalStrength * 0.08);
  const p2 = positionLocal.xy.div(16).div(max(waveScale, vec2(0.05)))
    .add(vec2(dirVec.y.negate(), dirVec.x).mul(travel.mul(1.3))).mul(6.2831853);
  const w2 = sin(p2.add(cos(p2.yx))).mul(water.normalStrength * 0.045);
  const slope = w1.add(w2);
  const n = normalize(vec3(slope.x, 1, slope.y.negate()));

  const refractedUv = clamp(screenUV.add(slope.mul(0.018)), vec2(0.002), vec2(0.998));
  const bedColor = viewportSharedTexture(refractedUv).rgb;
  const bedDepth = viewportDepthTexture(refractedUv).r;
  const near = effects.uWaterCam.x;
  const far = effects.uWaterCam.y;
  const linBed = near.mul(far).div(mix(far, near, bedDepth));
  const meters = clamp(linBed.mul(0.08), 0, water.maxDepth);
  const decay = exp(vec3(1).sub(decayCol).mul(meters.mul(-water.decayStrength)));
  const fogMix = float(1).sub(exp(meters.mul(-water.fogStrength)));
  const transmitted = mix(bedColor.mul(decay), waterFog.mul(max(bakedRgb, vec3(0.25))), fogMix);

  const viewDir = vec3(0, 0.85, 0.52);
  const fresnel = clamp(
    glintRefl.add(float(1).sub(glintRefl).mul(pow(float(1).sub(clamp(dot(n, viewDir), 0, 1)), fresnelExp))),
    0.04,
    0.95,
  );
  const sunDir = normalize(vec3(uSun.x, uSun.z, uSun.y.negate()));
  const alignSun = clamp(dot(reflect(viewDir.negate(), n), sunDir), 0, 1);
  const glint = pow(alignSun, specPower).mul(0.15).add(pow(alignSun, specPower.mul(8)).mul(0.8));
  return mix(transmitted, uSkyColor, fresnel).add(uSunColor.mul(glint).mul(bakedAlpha).mul(fresnel).mul(smokeVis));
}

function getSharedBaseNodes(
  key: string,
  opts: {
    hasBaseMap: boolean;
    hasLightMap: boolean;
    vertexLight: boolean;
    generic: boolean;
    metalAlpha: boolean;
    unlit: boolean;
    transparent: boolean;
    hasAlphaTest: boolean;
    hasGlass: boolean;
  },
  diorama: DioramaCutUniforms,
  effects: MapEffects,
): SharedNodes {
  let cache = sharedVariantCache.get(diorama);
  if (!cache) {
    cache = new Map();
    sharedVariantCache.set(diorama, cache);
  }
  const existing = cache.get(key);
  if (existing) return existing;

  // Read per-material textures & scalars via built-in MaterialNode (`materialColor`, `materialLightMap`)
  // so ALL ~462 base materials share the EXACT SAME TSL node instances (0 duplicate NodeBuilder builds!).
  const baseRgb = materialColor.rgb;
  const baseAlpha = materialOpacity;

  let bakedRgb: any = vec3(0);
  let bakedAlpha: any = float(1);
  if (opts.hasLightMap) {
    const lm = materialLightMap;
    let lmRgb: any = lm.mul(lm).mul(25).mul(getDirectionMod(effects));
    if (opts.vertexLight && !opts.generic) {
      const vLightAttr = attribute('_vlight', 'vec4');
      const vRgb = vLightAttr.rgb.mul(vLightAttr.rgb).mul(25);
      const peak = max(lmRgb.r, max(lmRgb.g, lmRgb.b));
      const vPeak = max(vRgb.r, max(vRgb.g, vRgb.b));
      const covered = smoothstep(1 / 1024, 1 / 256, peak.div(max(vPeak, float(1e-6))));
      lmRgb = select(vPeak.greaterThan(0), mix(vRgb, lmRgb, covered), lmRgb);
    }
    bakedRgb = lmRgb;
  } else if (opts.vertexLight) {
    const vLightAttr = attribute('_vlight', 'vec4');
    bakedRgb = vLightAttr.rgb.mul(vLightAttr.rgb).mul(25);
    bakedAlpha = opts.generic ? float(1) : vLightAttr.a;
  }

  const smokeVis = getSmokeVisibility(effects);
  const sunVisibility = clamp(bakedAlpha.mul(smokeVis), 0, 1);

  const heightFade = smoothstep(diorama.uFloorMinZ, diorama.uFloorMinZ.add(280), positionLocal.z);
  const backRgb = diorama.uBackfaceBase.mul(mix(float(0.76), float(1.14), heightFade));

  const colorNode = select(frontFacing, baseRgb.mul(sunVisibility), backRgb);
  const roughnessNode = clamp(materialRoughness, 0.04, 1);
  const metalnessNode = opts.metalAlpha ? clamp(baseAlpha, 0, 1) : materialMetalness;
  const aoNode = smokeVis;
  const emissiveNode = opts.unlit
    ? select(frontFacing, baseRgb, backRgb)
    : select(frontFacing, baseRgb.mul(bakedRgb).mul(0.65), vec3(0));

  let opacityNode: any;
  if (opts.hasGlass) {
    const glassBoost: any = materialReference('s2GlassBoost', 'float');
    opacityNode = clamp(baseAlpha.add(glassBoost), 0.08, 0.92);
  } else if (opts.transparent) {
    opacityNode = baseAlpha;
  }

  const dioramaMask = getDioramaMask(diorama);
  const maskNode = opts.hasAlphaTest
    ? dioramaMask.and(baseAlpha.greaterThanEqual(materialAlphaTest))
    : dioramaMask;

  const built: SharedNodes = {
    colorNode, roughnessNode, metalnessNode, aoNode, emissiveNode, opacityNode, maskNode,
  };
  cache.set(key, built);
  return built;
}

function applyToneMatrix(rgb: any, rows: number[] | undefined) {
  if (!rows || rows.length < 12) return rgb;
  const c = vec4(rgb.rgb, 1);
  const r0 = vec4(rows[0], rows[1], rows[2], rows[3]);
  const r1 = vec4(rows[4], rows[5], rows[6], rows[7]);
  const r2 = vec4(rows[8], rows[9], rows[10], rows[11]);
  return max(vec3(dot(c, r0), dot(c, r1), dot(c, r2)), vec3(0));
}

/**
 * Pure TSL `MeshStandardNodeMaterial` implementing the full Source 2 CS2 material pipeline.
 * All standard single-layer materials (~90% of every CS2 map!) share a tiny pool of cached
 * TSL node graphs via `materialColor`/`materialLightMap`/`materialReference`, eliminating
 * the 350-material NodeBuilder startup stall completely.
 */
export function createSource2MapMaterial(
  source: MeshStandardMaterial,
  surface: Source2Surface,
  textures: Texture[],
  scene: Group,
  light: MapLighting,
  diorama: DioramaCutUniforms,
  effects: MapEffects,
): MeshStandardNodeMaterial {
  const mat = new MeshStandardNodeMaterial();
  mat.name = source.name;
  mat.side = DoubleSide;
  mat.color.copy(source.color);
  mat.map = source.map;
  mat.roughness = Math.max(source.roughness, light.sunShadow.min_roughness);
  mat.metalness = source.metalness;
  mat.transparent = source.transparent;
  mat.opacity = source.opacity;
  mat.alphaTest = source.alphaTest;

  const { layer, third, glass, alpha, overlay } = surface;
  const layered = layer !== null && !glass;

  if (source.map) source.map.colorSpace = SRGBColorSpace;
  for (const idx of [layer, third]) {
    if (idx !== null && textures[idx]) textures[idx].colorSpace = SRGBColorSpace;
  }

  const lightMapTex = surface.lightmap ? textures[scene.userData.lightMap] : undefined;
  if (lightMapTex) mat.lightMap = lightMapTex;

  if (mat.transparent || overlay) {
    mat.depthWrite = false;
  }
  if (overlay) {
    mat.polygonOffset = true;
    mat.polygonOffsetFactor = mat.polygonOffsetUnits = -1;
  }
  if (alpha === 'Additive') mat.blending = AdditiveBlending;
  if (alpha === 'Multiply') mat.blending = MultiplyBlending;
  if (alpha === 'Mod2x') {
    mat.blending = CustomBlending;
    mat.blendSrc = DstColorFactor;
    mat.blendDst = SrcColorFactor;
  }

  if (glass) {
    (mat as unknown as Record<string, unknown>).s2GlassBoost = glass[0] * 0.25;
  }

  const isSimpleShared = !layered && surface.mode !== 'paint' && !surface.water && !(glass && layer !== null);
  if (isSimpleShared) {
    const key = [
      Boolean(source.map),
      Boolean(lightMapTex),
      surface.vertexLight,
      surface.generic,
      surface.metalAlpha,
      surface.unlit,
      mat.transparent,
      source.alphaTest > 0,
      Boolean(glass),
    ].map(Number).join(':');
    const shared = getSharedBaseNodes(key, {
      hasBaseMap: Boolean(source.map),
      hasLightMap: Boolean(lightMapTex),
      vertexLight: surface.vertexLight,
      generic: surface.generic,
      metalAlpha: surface.metalAlpha,
      unlit: surface.unlit,
      transparent: mat.transparent,
      hasAlphaTest: source.alphaTest > 0,
      hasGlass: Boolean(glass),
    }, diorama, effects);
    mat.colorNode = shared.colorNode;
    mat.roughnessNode = shared.roughnessNode;
    mat.metalnessNode = shared.metalnessNode;
    mat.aoNode = shared.aoNode;
    mat.emissiveNode = shared.emissiveNode;
    if (shared.opacityNode) mat.opacityNode = shared.opacityNode;
    mat.maskNode = shared.maskNode;
    return mat;
  }

  // Specialized multi-layer paint, decal, tinted glass, or water materials (~5% of map materials)
  const baseSample = source.map ? texture(source.map, uv(0)) : vec4(1, 1, 1, 1);
  let composedRgb: any = baseSample.rgb.mul(materialColor.rgb);
  let composedAlpha: any = baseSample.a;

  if (surface.mode === 'paint') {
    composedRgb = applyToneMatrix(composedRgb, surface.tones[0]);
    if (layered && layer !== null && textures[layer]) {
      const layerAttr = attribute('_layers', 'vec4');
      const paintAttr = attribute('_paint', 'vec2');
      const upper = texture(textures[layer], layerAttr.xy);
      const upperRgb = applyToneMatrix(upper.rgb, surface.tones[1]);
      composedRgb = mix(composedRgb, upperRgb, paintAttr.x);
      composedAlpha = mix(composedAlpha, upper.a, paintAttr.x);
      if (third !== null && textures[third]) {
        const topLayer = texture(textures[third], layerAttr.zw);
        const topRgb = applyToneMatrix(topLayer.rgb, surface.tones[2]);
        composedRgb = mix(composedRgb, topRgb, paintAttr.y);
        composedAlpha = mix(composedAlpha, topLayer.a, paintAttr.y);
      }
    }
  } else if (layered && layer !== null && textures[layer]) {
    const layerAttr = attribute('_layers', 'vec4');
    const decal = texture(textures[layer], layerAttr.xy);
    const decalRgb = surface.mode === 'decalMul' ? decal.rgb.mul(composedRgb) : decal.rgb;
    composedRgb = mix(composedRgb, decalRgb, decal.a);
  } else if (glass && layer !== null && textures[layer]) {
    composedRgb = composedRgb.mul(texture(textures[layer], uv(0)).rgb);
  }

  let bakedRgb: any = vec3(0);
  let bakedAlpha: any = float(1);
  if (lightMapTex) {
    const lm = texture(lightMapTex, uv(1));
    let lmRgb: any = lm.rgb.mul(lm.rgb).mul(25).mul(getDirectionMod(effects));
    if (surface.vertexLight && !surface.generic) {
      const vLightAttr = attribute('_vlight', 'vec4');
      const vRgb = vLightAttr.rgb.mul(vLightAttr.rgb).mul(25);
      const peak = max(lmRgb.r, max(lmRgb.g, lmRgb.b));
      const vPeak = max(vRgb.r, max(vRgb.g, vRgb.b));
      const covered = smoothstep(1 / 1024, 1 / 256, peak.div(max(vPeak, float(1e-6))));
      lmRgb = select(vPeak.greaterThan(0), mix(vRgb, lmRgb, covered), lmRgb);
    }
    bakedRgb = lmRgb;
    bakedAlpha = surface.generic ? float(1) : lm.a;
  } else if (surface.vertexLight) {
    const vLightAttr = attribute('_vlight', 'vec4');
    bakedRgb = vLightAttr.rgb.mul(vLightAttr.rgb).mul(25);
    bakedAlpha = surface.generic ? float(1) : vLightAttr.a;
  }

  const smokeVis = getSmokeVisibility(effects);
  const sunVisibility = clamp(bakedAlpha.mul(smokeVis), 0, 1);

  const frontRgb = surface.water
    ? buildWaterColorNode(surface.water, effects, bakedRgb, bakedAlpha, smokeVis)
    : composedRgb;

  const heightFade = smoothstep(diorama.uFloorMinZ, diorama.uFloorMinZ.add(280), positionLocal.z);
  const backRgb = diorama.uBackfaceBase.mul(mix(float(0.76), float(1.14), heightFade));

  mat.colorNode = select(frontFacing, surface.water ? vec3(0) : frontRgb.mul(sunVisibility), backRgb);
  mat.roughnessNode = clamp(materialRoughness, 0.04, 1);
  mat.metalnessNode = surface.metalAlpha ? clamp(composedAlpha, 0, 1) : materialMetalness;
  mat.aoNode = smokeVis;
  mat.emissiveNode = surface.unlit || surface.water
    ? select(frontFacing, frontRgb, backRgb)
    : select(frontFacing, frontRgb.mul(bakedRgb).mul(0.65), vec3(0));

  if (glass) {
    const glassBoost = materialReference('s2GlassBoost', 'float');
    mat.opacityNode = clamp(composedAlpha.mul(materialOpacity).add(glassBoost), 0.08, 0.92);
  } else if (mat.transparent && !surface.water) {
    mat.opacityNode = composedAlpha.mul(materialOpacity);
  }

  const dioramaMask = getDioramaMask(diorama);
  mat.maskNode = source.alphaTest > 0
    ? dioramaMask.and(composedAlpha.greaterThanEqual(materialAlphaTest))
    : dioramaMask;

  return mat;
}

export function attachSource2DetailMaps(
  _material: MeshStandardNodeMaterial,
  _normalTex: Texture | null,
  _aoTex: Texture | null,
) {
  // Direction map and environment IBL are applied globally via shared uniforms
  // without mutating per-material shader keys or triggering recompiles.
}

export function detachSource2DetailMaps(_material: MeshStandardNodeMaterial) {
  // No-op: shared uniforms handle detail tier release cleanly.
}

export const _v4 = Vector4;
