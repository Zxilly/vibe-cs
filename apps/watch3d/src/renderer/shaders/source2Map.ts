import {
  AdditiveBlending, CustomBlending, DoubleSide, DstColorFactor, Group,
  MeshStandardMaterial, MeshStandardNodeMaterial, MultiplyBlending,
  SrcColorFactor, SRGBColorSpace, Texture,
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

function applyToneMatrix(rgb: any, rows: number[] | undefined) {
  if (!rows || rows.length < 12) return rgb;
  const r0 = vec4(rows[0], rows[1], rows[2], rows[3]);
  const r1 = vec4(rows[4], rows[5], rows[6], rows[7]);
  const r2 = vec4(rows[8], rows[9], rows[10], rows[11]);
  const c = vec4(rgb, 1);
  return max(vec3(dot(c, r0), dot(c, r1), dot(c, r2)), vec3(0));
}

/**
 * Source 2 ParticleShadowSystem in pure TSL: projects each active smoke grenade
 * along the sun direction onto receiving map & water surfaces.
 */
function createSmokeVisibilityNode(effects: MapEffects) {
  return Fn(() => {
    const vis = float(1).toVar();
    If(effects.uSmokeCount.greaterThan(0), () => {
      const count = effects.uSmokeCount;
      const sun = effects.uSun;
      const receiver = positionLocal;
      Loop({ start: int(0), end: int(16), type: 'int', condition: '<' }, ({ i }) => {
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

/**
 * Source 2 Water in pure TSL: animated cross-wave normal, Fresnel reflection,
 * sun specular glint, AND viewportSharedTexture bed refraction + Beer-Lambert depth decay.
 */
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

    // Screen-space bed refraction + Beer-Lambert depth absorption via TSL viewportSharedTexture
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
 * Pure TSL `MeshStandardNodeMaterial` implementing the full Source 2 CS2 material pipeline:
 * - 3-layer paint blending + `correctTint` + decals + glass
 * - `normalMap.a` roughness + `albedo.a` metalness + AO
 * - Baked lightmap / `_vlight` + `directionMap` directional modulation + `baked.a` sun visibility
 * - Real-time `smokeVisibility` smoke grenade shadows
 * - Water refraction + Beer-Lambert depth absorption
 * - `.nav` playable-area & view-direction smart roof cut (`maskNode`, shared with shadow pass)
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

  const composedColor = Fn(() => {
    const col = baseSample.toVar();
    if (surface.mode === 'paint') {
      col.rgb.assign(applyToneMatrix(col.rgb, surface.tones[0]));
      if (layered && layer !== null && textures[layer]) {
        const layerAttr = attribute('_layers', 'vec4');
        const paintAttr = attribute('_paint', 'vec2');
        const upper = texture(textures[layer], layerAttr.xy).toVar();
        upper.rgb.assign(applyToneMatrix(upper.rgb, surface.tones[1]));
        col.assign(mix(col, upper, paintAttr.x));
        if (third !== null && textures[third]) {
          const topLayer = texture(textures[third], layerAttr.zw).toVar();
          topLayer.rgb.assign(applyToneMatrix(topLayer.rgb, surface.tones[2]));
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

  // Source 2 baked lightmap / vertex light + directionMap directional modulation + baked.a sun visibility
  const lightMapTex = surface.lightmap ? textures[scene.userData.lightMap] : undefined;
  const baked = Fn(() => {
    const vLightAttr = surface.vertexLight ? attribute('_vlight', 'vec4') : vec4(0, 0, 0, 1);
    const vRgb = vLightAttr.rgb.mul(vLightAttr.rgb).mul(25);
    const res = vec4(vRgb, surface.generic ? float(1) : vLightAttr.a).toVar();

    if (lightMapTex) {
      const lm = texture(lightMapTex, uv(1));
      const lmRgb = lm.rgb.mul(lm.rgb).mul(25).toVar();
      // Directional lightmap modulation from detail.glbuf (`uDirectionTex`)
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

  const smokeVis = createSmokeVisibilityNode(effects);
  const sunVisibility = clamp(baked.a.mul(smokeVis), 0, 1);

  const baseTint = vec3(source.color.r, source.color.g, source.color.b);
  const frontRgb = surface.water
    ? buildWaterColorNode(surface.water, effects, baked.rgb, baked.a, smokeVis)
    : composedColor.rgb.mul(baseTint);

  // Architectural backface cut-cap color
  const heightFade = smoothstep(diorama.uFloorMinZ, diorama.uFloorMinZ.add(280), positionLocal.z);
  const backRgb = diorama.uBackfaceBase.mul(mix(float(0.76), float(1.14), heightFade));

  // Scale direct-lit diffuse by baked.a * smokeVisibility so shaded interiors & smoke shadows darken accurately
  mat.colorNode = select(frontFacing, surface.water ? vec3(0) : frontRgb.mul(sunVisibility), backRgb);

  // Source 2 packs roughness in normalMap.a and metalness in albedo.a
  const hasNormalMap = uniform(0);
  const hasAoMap = uniform(0);
  const fallbackTex = baseMap ?? diorama.navMaskTex.value;
  const normalTexNode = texture(fallbackTex, uv(0));
  const aoTexNode = texture(fallbackTex, uv(0));

  const baseRough = float(Math.max(source.roughness, light.sunShadow.min_roughness));
  mat.roughnessNode = select(
    hasNormalMap.greaterThan(0.5),
    clamp(baseRough.mul(normalTexNode.a), 0.04, 1),
    baseRough,
  );
  mat.metalnessNode = surface.metalAlpha
    ? clamp(composedColor.a, 0, 1)
    : float(source.metalness);
  mat.aoNode = select(hasAoMap.greaterThan(0.5), aoTexNode.r.mul(smokeVis), smokeVis);

  if (surface.unlit || surface.water) {
    mat.emissiveNode = select(frontFacing, frontRgb, backRgb);
  } else {
    mat.emissiveNode = select(frontFacing, frontRgb.mul(baked.rgb).mul(0.65), vec3(0));
  }

  const baseAlpha = composedColor.a.mul(source.opacity);
  if (glass) {
    mat.opacityNode = clamp(baseAlpha.add(glass[0] * 0.25), 0.08, 0.92);
  } else if (mat.transparent && !surface.water) {
    mat.opacityNode = baseAlpha;
  }

  // Unified TSL roof cut + alpha test (automatically shared by color and shadow passes)
  const dioramaMask = createDioramaMaskNode(diorama);
  if (source.alphaTest > 0) {
    mat.maskNode = dioramaMask.and(composedColor.a.greaterThanEqual(source.alphaTest));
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

export function attachSource2DetailMaps(
  material: MeshStandardNodeMaterial,
  normalTex: Texture | null,
  aoTex: Texture | null,
) {
  const extras = material.userData.s2Nodes as Source2NodeExtras | undefined;
  if (!extras) return;
  if (normalTex && extras.normalTexNode) {
    material.normalMap = normalTex;
    extras.normalTexNode.value = normalTex;
    extras.hasNormalMap.value = 1;
  }
  if (aoTex && extras.aoTexNode) {
    extras.aoTexNode.value = aoTex;
    extras.hasAoMap.value = 1;
  }
  material.needsUpdate = true;
}

export function detachSource2DetailMaps(material: MeshStandardNodeMaterial) {
  const extras = material.userData.s2Nodes as Source2NodeExtras | undefined;
  if (!extras) return;
  material.normalMap = null;
  extras.hasNormalMap.value = 0;
  extras.hasAoMap.value = 0;
  material.needsUpdate = true;
}
