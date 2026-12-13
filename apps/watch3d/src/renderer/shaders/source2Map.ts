import {
  AdditiveBlending, CustomBlending, DataTexture, DoubleSide, DstColorFactor, Group,
  MeshStandardMaterial, MeshStandardNodeMaterial, MultiplyBlending, NoColorSpace,
  RepeatWrapping, RGBAFormat, SrcColorFactor, SRGBColorSpace, Texture, Vector4,
} from 'three/webgpu';
import {
  Fn, If, Loop, attribute, clamp, cos, dot, exp, float, frontFacing, int,
  length, materialAlphaTest, materialAO, materialColor, materialLightMap,
  materialMetalness, materialOpacity, materialReference, materialRoughness,
  max, mix, normalize, positionLocal, pow, reflect, screenUV, select, sin,
  smoothstep, uv, vec2, vec3, vec4, viewportDepthTexture, viewportSharedTexture,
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

function makeNeutralTex(rgba: [number, number, number, number], channel = 0): DataTexture {
  const tex = new DataTexture(new Uint8Array(rgba), 1, 1, RGBAFormat);
  tex.colorSpace = NoColorSpace;
  tex.wrapS = tex.wrapT = RepeatWrapping;
  tex.channel = channel;
  tex.needsUpdate = true;
  return tex;
}

const NEUTRAL_WHITE_TEX = makeNeutralTex([255, 255, 255, 255], 0);
const NEUTRAL_NORMAL_TEX = makeNeutralTex([128, 128, 255, 255], 0);
const NEUTRAL_AO_TEX = makeNeutralTex([255, 255, 255, 255], 0);
const NEUTRAL_AO_TEX_UV1 = makeNeutralTex([255, 255, 255, 255], 1);

const sharedDioramaMasks = new WeakMap<DioramaCutUniforms, ReturnType<typeof createDioramaMaskNode>>();
const sharedSmokeVis = new WeakMap<MapEffects, ReturnType<typeof buildSmokeVisibilityNode>>();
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

/**
 * True Source 2 tangent-space directional lightmap modulation:
 * `nTan` is decoded from `material.normalMap` (which starts at neutral (0, 0, 1) so
 * dot(dirTan, (0, 0, 1)) / dirTan.z == 1.0 before `detail.glbuf` loads, and delivers real
 * directional lightmap relief on brick/stucco/wood once normal maps swap in with zero recompile).
 */
function buildDirectionMod(effects: MapEffects, normalSample: any) {
  const nTan = normalize(normalSample.xyz.mul(2).sub(1));
  const dirSample = effects.uDirectionTex.sample(uv(1));
  const dirTan = dirSample.xyz.mul(2).sub(1);
  return select(
    effects.uHasDirection.greaterThan(0.5),
    clamp(dot(dirTan, nTan).div(max(dirTan.z, float(0.2))), float(0.25), float(2.0)),
    float(1),
  );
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

const IDENTITY_ROW0 = new Vector4(1, 0, 0, 0);
const IDENTITY_ROW1 = new Vector4(0, 1, 0, 0);
const IDENTITY_ROW2 = new Vector4(0, 0, 1, 0);

function matFloatRef(property: string, fallback = 0): any {
  const ref: any = materialReference(property, 'float');
  const origGet = ref.getValueFromReference.bind(ref);
  ref.getValueFromReference = (obj?: unknown) => {
    const target = obj ?? ref.reference;
    return target ? (origGet(target) ?? fallback) : fallback;
  };
  return ref;
}

function matVec4Ref(property: string, fallback: Vector4): any {
  const ref: any = materialReference(property, 'vec4');
  const origGet = ref.getValueFromReference.bind(ref);
  ref.getValueFromReference = (obj?: unknown) => {
    const target = obj ?? ref.reference;
    return target ? (origGet(target) ?? fallback) : fallback;
  };
  return ref;
}

function matTexRef(property: string, fallback: Texture, getUV?: () => any): any {
  const ref: any = materialReference(property, 'texture');
  const origGet = ref.getValueFromReference.bind(ref);
  ref.getValueFromReference = (obj?: unknown) => {
    const target = obj ?? ref.reference;
    return target ? (origGet(target) ?? fallback) : fallback;
  };
  ref.setNodeType('texture');
  ref.node.value = fallback;
  return getUV ? ref.context({ getUV }) : ref;
}

function applyToneRef(rgb: any, prefix: 's2Tone0' | 's2Tone1' | 's2Tone2') {
  const c = vec4(rgb.rgb, 1);
  const r0 = matVec4Ref(`${prefix}0`, IDENTITY_ROW0);
  const r1 = matVec4Ref(`${prefix}1`, IDENTITY_ROW1);
  const r2 = matVec4Ref(`${prefix}2`, IDENTITY_ROW2);
  return max(vec3(dot(c, r0), dot(c, r1), dot(c, r2)), vec3(0));
}

function assignToneRows(
  target: Record<string, unknown>,
  prefix: 's2Tone0' | 's2Tone1' | 's2Tone2',
  rows: number[] | undefined,
) {
  if (rows && rows.length >= 12) {
    target[`${prefix}0`] = new Vector4(rows[0], rows[1], rows[2], rows[3]);
    target[`${prefix}1`] = new Vector4(rows[4], rows[5], rows[6], rows[7]);
    target[`${prefix}2`] = new Vector4(rows[8], rows[9], rows[10], rows[11]);
  } else {
    target[`${prefix}0`] = new Vector4(1, 0, 0, 0);
    target[`${prefix}1`] = new Vector4(0, 1, 0, 0);
    target[`${prefix}2`] = new Vector4(0, 0, 1, 0);
  }
}

interface SharedTemplateOpts {
  kind: 'base' | 'paint' | 'decal' | 'decalMul' | 'glassLayered';
  hasLayer: boolean;
  hasThird: boolean;
  hasLightMap: boolean;
  vertexLight: boolean;
  generic: boolean;
  metalAlpha: boolean;
  unlit: boolean;
  transparent: boolean;
  hasAlphaTest: boolean;
  hasGlass: boolean;
}

function getSharedMapNodes(
  key: string,
  opts: SharedTemplateOpts,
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

  // Read per-material textures & scalars via MaterialNode / materialReference so ALL ~486
  // non-water map materials (base, paint, decal, glass) share a tiny pool of cached pipelines!
  const normalSample = matTexRef('normalMap', NEUTRAL_NORMAL_TEX);

  let composedRgb: any;
  let composedAlpha: any;

  if (opts.kind === 'base') {
    composedRgb = materialColor.rgb;
    composedAlpha = materialOpacity;
  } else {
    const baseSample = matTexRef('s2BaseMap', NEUTRAL_WHITE_TEX);
    composedRgb = baseSample.rgb.mul(materialColor.rgb);
    composedAlpha = baseSample.a.mul(materialOpacity);

    if (opts.kind === 'paint') {
      composedRgb = applyToneRef(composedRgb, 's2Tone0');
      if (opts.hasLayer) {
        const layerAttr = attribute('_layers', 'vec4');
        const paintAttr = attribute('_paint', 'vec2');
        const upper = matTexRef('s2LayerMap', NEUTRAL_WHITE_TEX, () => layerAttr.xy);
        const upperRgb = applyToneRef(upper.rgb, 's2Tone1');
        composedRgb = mix(composedRgb, upperRgb, paintAttr.x);
        composedAlpha = mix(composedAlpha, upper.a.mul(materialOpacity), paintAttr.x);
        if (opts.hasThird) {
          const topLayer = matTexRef('s2ThirdMap', NEUTRAL_WHITE_TEX, () => layerAttr.zw);
          const topRgb = applyToneRef(topLayer.rgb, 's2Tone2');
          composedRgb = mix(composedRgb, topRgb, paintAttr.y);
          composedAlpha = mix(composedAlpha, topLayer.a.mul(materialOpacity), paintAttr.y);
        }
      }
    } else if (opts.kind === 'decal' || opts.kind === 'decalMul') {
      if (opts.hasLayer) {
        const layerAttr = attribute('_layers', 'vec4');
        const decal = matTexRef('s2LayerMap', NEUTRAL_WHITE_TEX, () => layerAttr.xy);
        const decalRgb = opts.kind === 'decalMul' ? decal.rgb.mul(composedRgb) : decal.rgb;
        composedRgb = mix(composedRgb, decalRgb, decal.a);
      }
    } else if (opts.kind === 'glassLayered' && opts.hasLayer) {
      const tintTex = matTexRef('s2LayerMap', NEUTRAL_WHITE_TEX);
      composedRgb = composedRgb.mul(tintTex.rgb);
    }
  }

  let bakedRgb: any = vec3(0);
  let bakedAlpha: any = float(1);
  if (opts.hasLightMap) {
    const lm = materialLightMap;
    let lmRgb: any = lm.mul(lm).mul(25).mul(buildDirectionMod(effects, normalSample));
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

  const colorNode = select(frontFacing, composedRgb.mul(sunVisibility), backRgb);
  const roughnessNode = clamp(materialRoughness.mul(normalSample.a), 0.04, 1);
  const metalnessNode = opts.metalAlpha ? clamp(composedAlpha, 0, 1) : materialMetalness;
  const aoNode = smokeVis.mul(materialAO);
  const emissiveNode = opts.unlit
    ? select(frontFacing, composedRgb, backRgb)
    : select(frontFacing, composedRgb.mul(bakedRgb).mul(0.65), vec3(0));

  let opacityNode: any;
  if (opts.hasGlass) {
    const glassBoost: any = matFloatRef('s2GlassBoost', 0);
    opacityNode = clamp(composedAlpha.add(glassBoost), 0.08, 0.92);
  } else if (opts.transparent) {
    opacityNode = composedAlpha;
  }

  const dioramaMask = getDioramaMask(diorama);
  const maskNode = opts.hasAlphaTest
    ? dioramaMask.and(composedAlpha.greaterThanEqual(materialAlphaTest))
    : dioramaMask;

  const built: SharedNodes = {
    colorNode, roughnessNode, metalnessNode, aoNode, emissiveNode, opacityNode, maskNode,
  };
  cache.set(key, built);
  return built;
}

/**
 * Pure TSL `MeshStandardNodeMaterial` implementing the full Source 2 CS2 material pipeline.
 * Every non-water map material (~99.5% of every CS2 map: base, 3-layer paint, decal, and glass)
 * shares a small cached pool of TSL node templates via `materialReference`, and pre-binds neutral
 * 1x1 `normalMap` + `aoMap` slots so `detail.glbuf` textures swap in with ZERO WebGPU recompiles.
 */
export function createSource2MapMaterial(
  source: MeshStandardMaterial,
  surface: Source2Surface,
  textures: Texture[],
  scene: Group,
  light: MapLighting,
  diorama: DioramaCutUniforms,
  effects: MapEffects,
  aoTexCoord = 0,
): MeshStandardNodeMaterial {
  const mat = new MeshStandardNodeMaterial();
  const bag = mat as unknown as Record<string, unknown>;
  mat.name = source.name;
  mat.side = DoubleSide;
  mat.color.copy(source.color);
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
    bag.s2GlassBoost = glass[0] * 0.25;
  }

  // Dedicated water refraction shader (0-2 meshes per map).
  if (surface.water) {
    let bakedRgb: any = vec3(0);
    let bakedAlpha: any = float(1);
    if (lightMapTex) {
      const lm = materialLightMap;
      bakedRgb = lm.mul(lm).mul(25);
    } else if (surface.vertexLight) {
      const vLightAttr = attribute('_vlight', 'vec4');
      bakedRgb = vLightAttr.rgb.mul(vLightAttr.rgb).mul(25);
      bakedAlpha = surface.generic ? float(1) : vLightAttr.a;
    }
    const smokeVis = getSmokeVisibility(effects);
    const frontRgb = buildWaterColorNode(surface.water, effects, bakedRgb, bakedAlpha, smokeVis);
    const heightFade = smoothstep(diorama.uFloorMinZ, diorama.uFloorMinZ.add(280), positionLocal.z);
    const backRgb = diorama.uBackfaceBase.mul(mix(float(0.76), float(1.14), heightFade));
    mat.colorNode = select(frontFacing, vec3(0), backRgb);
    mat.roughnessNode = clamp(materialRoughness, 0.04, 1);
    mat.metalnessNode = materialMetalness;
    mat.aoNode = smokeVis;
    mat.emissiveNode = select(frontFacing, frontRgb, backRgb);
    mat.maskNode = getDioramaMask(diorama);
    return mat;
  }

  // Pre-bind 1x1 neutral normalMap & aoMap slots so swapping in `detail.glbuf` textures later
  // updates only the GPU bind group with ZERO WGSL / PSO recompilation.
  mat.normalMap = NEUTRAL_NORMAL_TEX;
  mat.aoMap = aoTexCoord === 1 ? NEUTRAL_AO_TEX_UV1 : NEUTRAL_AO_TEX;
  bag.s2AoChannel = aoTexCoord;

  const hasLayerTex = layer !== null && Boolean(textures[layer]);
  const hasThirdTex = third !== null && Boolean(textures[third]);
  let kind: SharedTemplateOpts['kind'] = 'base';
  if (surface.mode === 'paint') {
    kind = 'paint';
  } else if (layered && hasLayerTex) {
    kind = surface.mode === 'decalMul' ? 'decalMul' : 'decal';
  } else if (glass && hasLayerTex) {
    kind = 'glassLayered';
  }

  if (kind === 'base') {
    mat.map = source.map;
  } else {
    // Keep mat.map = null so `materialColor` is ONLY mat.color (avoiding albedo * albedo squaring).
    bag.s2BaseMap = source.map ?? NEUTRAL_WHITE_TEX;
    bag.s2LayerMap = hasLayerTex ? textures[layer!] : NEUTRAL_WHITE_TEX;
    bag.s2ThirdMap = hasThirdTex ? textures[third!] : NEUTRAL_WHITE_TEX;
    if (kind === 'paint') {
      assignToneRows(bag, 's2Tone0', surface.tones[0]);
      assignToneRows(bag, 's2Tone1', surface.tones[1]);
      assignToneRows(bag, 's2Tone2', surface.tones[2]);
    }
  }

  const key = [
    kind,
    kind === 'base' ? Number(Boolean(source.map)) : Number(hasLayerTex),
    Number(kind === 'paint' && hasLayerTex && hasThirdTex),
    Number(Boolean(lightMapTex)),
    Number(surface.vertexLight),
    Number(surface.generic),
    Number(surface.metalAlpha),
    Number(surface.unlit),
    Number(mat.transparent),
    Number(source.alphaTest > 0),
    Number(Boolean(glass)),
    Number(aoTexCoord === 1),
  ].join(':');

  const shared = getSharedMapNodes(key, {
    kind,
    hasLayer: hasLayerTex,
    hasThird: kind === 'paint' && hasLayerTex && hasThirdTex,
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

export function attachSource2DetailMaps(
  material: MeshStandardNodeMaterial,
  normalTex: Texture | null,
  aoTex: Texture | null,
) {
  // Never set `material.needsUpdate = true`: normalMap & aoMap were pre-bound to 1x1 neutral
  // textures at creation time, so MaterialReferenceNode swaps the GPU texture binding directly
  // on the next frame with ZERO WebGPU pipeline recompilation.
  if (material.normalMap) {
    material.normalMap = normalTex ?? NEUTRAL_NORMAL_TEX;
  }
  if (material.aoMap) {
    const aoChannel = (material as unknown as Record<string, unknown>).s2AoChannel === 1 ? 1 : 0;
    material.aoMap = aoTex ?? (aoChannel === 1 ? NEUTRAL_AO_TEX_UV1 : NEUTRAL_AO_TEX);
  }
}

export function detachSource2DetailMaps(material: MeshStandardNodeMaterial) {
  if (material.normalMap) {
    material.normalMap = NEUTRAL_NORMAL_TEX;
  }
  if (material.aoMap) {
    const aoChannel = (material as unknown as Record<string, unknown>).s2AoChannel === 1 ? 1 : 0;
    material.aoMap = aoChannel === 1 ? NEUTRAL_AO_TEX_UV1 : NEUTRAL_AO_TEX;
  }
}
