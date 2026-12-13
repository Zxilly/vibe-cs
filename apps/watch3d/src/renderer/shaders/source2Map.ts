import {
  AdditiveBlending, Color, CustomBlending, DoubleSide, DstColorFactor, Group,
  MeshStandardMaterial, MeshStandardNodeMaterial, MultiplyBlending,
  SrcColorFactor, SRGBColorSpace, Texture, Vector4,
} from 'three/webgpu';
import {
  Fn, If, Loop, attribute, clamp, cos, dot, exp, float, frontFacing, int,
  length, max, mix, normalLocal, normalize, positionLocal, pow, reflect,
  screenUV, select, sin, smoothstep, sqrt, texture, uniform, uv, vec2, vec3,
  vec4, viewportDepthTexture, viewportSharedTexture,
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

export interface Source2NodeExtras {
  normalTexNode?: ReturnType<typeof texture>;
  aoTexNode?: ReturnType<typeof texture>;
  hasNormalMap: { value: number };
  hasAoMap: { value: number };
}

// Cache shared TSL subgraph nodes so all ~350 map materials compile into ~5 shared GPU pipelines
// instead of 350 unique shaders (which freezes Chrome WebGPU DXC on map load).
const sharedDioramaMasks = new WeakMap<DioramaCutUniforms, ReturnType<typeof createDioramaMaskNode>>();
const sharedSmokeVis = new WeakMap<MapEffects, ReturnType<typeof buildSmokeVisibilityNode>>();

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

function toneRowsUniform(rows: number[] | undefined) {
  if (!rows || rows.length < 12) {
    return [
      uniform(new Vector4(1, 0, 0, 0)),
      uniform(new Vector4(0, 1, 0, 0)),
      uniform(new Vector4(0, 0, 1, 0)),
    ] as const;
  }
  return [
    uniform(new Vector4(rows[0], rows[1], rows[2], rows[3])),
    uniform(new Vector4(rows[4], rows[5], rows[6], rows[7])),
    uniform(new Vector4(rows[8], rows[9], rows[10], rows[11])),
  ] as const;
}

function applyToneUniform(rgb: any, rows: readonly [any, any, any]) {
  const c = vec4(rgb, 1);
  return max(vec3(dot(c, rows[0]), dot(c, rows[1]), dot(c, rows[2])), vec3(0));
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

  return Fn(() => {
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
  })();
}

/**
 * Pure TSL `MeshStandardNodeMaterial` implementing the full Source 2 CS2 material pipeline.
 * All per-material scalars/colors/tone-matrices are uniforms so all ~350 map materials
 * share a handful of compiled GPU pipelines (zero startup freeze on WebGPU/DXC).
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

  const baseMap = source.map;
  const baseSample = baseMap ? texture(baseMap, uv(0)) : vec4(1, 1, 1, 1);

  const tone0 = surface.mode === 'paint' ? toneRowsUniform(surface.tones[0]) : undefined;
  const tone1 = surface.mode === 'paint' && layered ? toneRowsUniform(surface.tones[1]) : undefined;
  const tone2 = surface.mode === 'paint' && layered && third !== null ? toneRowsUniform(surface.tones[2]) : undefined;

  const composedColor = Fn(() => {
    const col = baseSample.toVar();
    if (surface.mode === 'paint') {
      if (tone0) col.rgb.assign(applyToneUniform(col.rgb, tone0));
      if (layered && layer !== null && textures[layer]) {
        const layerAttr = attribute('_layers', 'vec4');
        const paintAttr = attribute('_paint', 'vec2');
        const upper = texture(textures[layer], layerAttr.xy).toVar();
        if (tone1) upper.rgb.assign(applyToneUniform(upper.rgb, tone1));
        col.assign(mix(col, upper, paintAttr.x));
        if (third !== null && textures[third]) {
          const topLayer = texture(textures[third], layerAttr.zw).toVar();
          if (tone2) topLayer.rgb.assign(applyToneUniform(topLayer.rgb, tone2));
          col.assign(mix(col, topLayer, paintAttr.y));
        }
      }
    } else if (layered && layer !== null && textures[layer]) {
      const layerAttr = attribute('_layers', 'vec4');
      const decal = texture(textures[layer], layerAttr.xy).toVar();
      if (surface.mode === 'decalMul') {
        decal.rgb.mulAssign(col.rgb);
      }
      col.rgb.assign(mix(col.rgb, decal.rgb, decal.a));
    } else if (glass && layer !== null && textures[layer]) {
      col.rgb.mulAssign(texture(textures[layer], uv(0)).rgb);
    }
    return col;
  })();

  const lightMapTex = surface.lightmap ? textures[scene.userData.lightMap] : undefined;
  const baked = Fn(() => {
    const vLightAttr = surface.vertexLight ? attribute('_vlight', 'vec4') : vec4(0, 0, 0, 1);
    const vRgb = vLightAttr.rgb.mul(vLightAttr.rgb).mul(25);
    const res = vec4(vRgb, surface.generic ? float(1) : vLightAttr.a).toVar();

    if (lightMapTex) {
      const lm = texture(lightMapTex, uv(1));
      const lmRgb = lm.rgb.mul(lm.rgb).mul(25).toVar();
      If(effects.uHasDirection.greaterThan(0.5), () => {
        const dir = effects.uDirectionTex.sample(uv(1)).rgb;
        const xy = dir.xy.mul(2).sub(1);
        const len = max(float(0.99619), length(xy));
        const xyClamped = xy.mul(float(0.99619).div(len));
        const z = sqrt(max(float(1).sub(dot(xyClamped, xyClamped)), float(0.007604)));
        const nDot = max(dot(vec3(xyClamped, z), normalize(normalLocal)), float(0)).div(z);
        lmRgb.mulAssign(mix(nDot, float(1), dir.b));
      });
      if (surface.vertexLight && !surface.generic) {
        const peak = max(lmRgb.r, max(lmRgb.g, lmRgb.b));
        const vPeak = max(vRgb.r, max(vRgb.g, vRgb.b));
        const covered = smoothstep(1 / 1024, 1 / 256, peak.div(max(vPeak, float(1e-6))));
        If(vPeak.greaterThan(0), () => {
          lmRgb.assign(mix(vRgb, lmRgb, covered));
        });
      }
      res.rgb.assign(lmRgb);
      res.a.assign(surface.generic ? float(1) : lm.a);
    }
    return res;
  })();

  const smokeVis = getSmokeVisibility(effects);
  const sunVisibility = clamp(baked.a.mul(smokeVis), 0, 1);

  const uBaseTint = uniform(new Color(source.color.r, source.color.g, source.color.b));
  const frontRgb = surface.water
    ? buildWaterColorNode(surface.water, effects, baked.rgb, baked.a, smokeVis)
    : composedColor.rgb.mul(uBaseTint);

  const heightFade = smoothstep(diorama.uFloorMinZ, diorama.uFloorMinZ.add(280), positionLocal.z);
  const backRgb = diorama.uBackfaceBase.mul(mix(float(0.76), float(1.14), heightFade));

  mat.colorNode = select(frontFacing, surface.water ? vec3(0) : frontRgb.mul(sunVisibility), backRgb);

  const hasNormalMap = uniform(0);
  const hasAoMap = uniform(0);
  const fallbackTex = baseMap ?? diorama.navMaskTex.value;
  const normalTexNode = texture(fallbackTex, uv(0));
  const aoTexNode = texture(fallbackTex, uv(0));

  const uBaseRough = uniform(Math.max(source.roughness, light.sunShadow.min_roughness));
  const uBaseMetal = uniform(source.metalness);
  mat.roughnessNode = select(
    hasNormalMap.greaterThan(0.5),
    clamp(uBaseRough.mul(normalTexNode.a), 0.04, 1),
    uBaseRough,
  );
  mat.metalnessNode = surface.metalAlpha ? clamp(composedColor.a, 0, 1) : uBaseMetal;
  mat.aoNode = select(hasAoMap.greaterThan(0.5), aoTexNode.r.mul(smokeVis), smokeVis);

  if (surface.unlit || surface.water) {
    mat.emissiveNode = select(frontFacing, frontRgb, backRgb);
  } else {
    mat.emissiveNode = select(frontFacing, frontRgb.mul(baked.rgb).mul(0.65), vec3(0));
  }

  const uBaseOpacity = uniform(source.opacity);
  const baseAlpha = composedColor.a.mul(uBaseOpacity);
  if (glass) {
    const uGlassBoost = uniform(glass[0] * 0.25);
    mat.opacityNode = clamp(baseAlpha.add(uGlassBoost), 0.08, 0.92);
  } else if (mat.transparent && !surface.water) {
    mat.opacityNode = baseAlpha;
  }

  const dioramaMask = getDioramaMask(diorama);
  if (source.alphaTest > 0) {
    const uAlphaTest = uniform(source.alphaTest);
    mat.maskNode = dioramaMask.and(composedColor.a.greaterThanEqual(uAlphaTest));
  } else {
    mat.maskNode = dioramaMask;
  }

  mat.userData.s2Nodes = {
    normalTexNode,
    aoTexNode,
    hasNormalMap,
    hasAoMap,
  } satisfies Source2NodeExtras;

  return mat;
}

/**
 * Hot-swaps streamed `detail.glbuf` normal.a (roughness) & AO maps via uniform/texture updates
 * WITHOUT triggering 350 shader recompiles (`material.needsUpdate = true`).
 */
export function attachSource2DetailMaps(
  material: MeshStandardNodeMaterial,
  normalTex: Texture | null,
  aoTex: Texture | null,
) {
  const extras = material.userData.s2Nodes as Source2NodeExtras | undefined;
  if (!extras) return;
  if (normalTex && extras.normalTexNode) {
    extras.normalTexNode.value = normalTex;
    extras.hasNormalMap.value = 1;
  }
  if (aoTex && extras.aoTexNode) {
    extras.aoTexNode.value = aoTex;
    extras.hasAoMap.value = 1;
  }
}

export function detachSource2DetailMaps(material: MeshStandardNodeMaterial) {
  const extras = material.userData.s2Nodes as Source2NodeExtras | undefined;
  if (!extras) return;
  extras.hasNormalMap.value = 0;
  extras.hasAoMap.value = 0;
}
