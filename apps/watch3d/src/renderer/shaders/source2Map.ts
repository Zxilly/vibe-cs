import {
  AdditiveBlending, CustomBlending, DoubleSide, DstColorFactor, Group,
  MeshStandardMaterial, MeshStandardNodeMaterial, MultiplyBlending,
  SrcColorFactor, SRGBColorSpace, Texture, Vector2, Vector3, Vector4,
} from 'three/webgpu';
import {
  Fn, attribute, clamp, cos, dot, float, frontFacing, max, mix,
  normalize, positionLocal, pow, reflect, select, sin, smoothstep,
  texture, uniform, uv, vec2, vec3, vec4,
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

function buildWaterColorNode(water: Water, effects: MapEffects) {
  const uTime = effects.uWaterTime;
  const uSun = effects.uSun;
  const uSunColor = effects.uSunColor;
  const uSkyColor = effects.uSkyColor;
  const waveScale = vec2(water.waveScale[0], water.waveScale[1]);
  const waterFog = vec3(water.fogColor[0], water.fogColor[1], water.fogColor[2]);
  const glintRefl = float(water.reflectance);
  const fresnelExp = float(Math.max(1, water.fresnelExponent));
  const specPower = float(Math.max(16, water.specularPower));

  return Fn(() => {
    const travel = uTime.mul(water.speed * 0.5);
    const p1 = positionLocal.xy.div(30).div(max(waveScale, vec2(0.05)))
      .add(vec2(Math.sin(water.direction), Math.cos(water.direction)).mul(travel))
      .mul(6.2831853);
    const w1 = sin(p1.add(cos(p1.yx))).mul(water.normalStrength * 0.08);
    const n = normalize(vec3(w1.x, 1, w1.y.negate()));
    const viewDir = vec3(0, 0.85, 0.52);
    const fresnel = clamp(
      glintRefl.add(float(1).sub(glintRefl).mul(pow(float(1).sub(clamp(dot(n, viewDir), 0, 1)), fresnelExp))),
      0.04,
      0.95,
    );
    const sunDir = normalize(vec3(uSun.x, uSun.z, uSun.y.negate()));
    const alignSun = clamp(dot(reflect(viewDir.negate(), n), sunDir), 0, 1);
    const glint = pow(alignSun, specPower).mul(0.15).add(pow(alignSun, specPower.mul(8)).mul(0.8));
    return mix(waterFog, uSkyColor, fresnel).add(uSunColor.mul(glint).mul(fresnel));
  })();
}

/**
 * Pure TSL `MeshStandardNodeMaterial` replacing the legacy GLSL `.replace('#include <...>')` chain.
 * Supports Source 2 3-layer paint blending, decals, glass, water, normal.a roughness,
 * albedo.a metalness, baked lightmaps/vertex light, and `.nav` view-aware roof cut.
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

  // Layer / Paint / Decal / Glass color composition in pure TSL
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

  const baseTint = vec3(source.color.r, source.color.g, source.color.b);
  const frontRgb = surface.water
    ? buildWaterColorNode(surface.water, effects)
    : composedColor.rgb.mul(baseTint);

  // Architectural backface cut-cap color (dark solid interior cross-section on cut walls)
  const heightFade = smoothstep(diorama.uFloorMinZ, diorama.uFloorMinZ.add(280), positionLocal.z);
  const backRgb = diorama.uBackfaceBase.mul(mix(float(0.76), float(1.14), heightFade));

  mat.colorNode = select(frontFacing, frontRgb, backRgb);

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
  mat.aoNode = select(hasAoMap.greaterThan(0.5), aoTexNode.r, float(1));

  // Source 2 baked lightmap / vertex light indirect irradiance
  const lightMapTex = surface.lightmap ? textures[scene.userData.lightMap] : undefined;
  const bakedNode = Fn(() => {
    if (lightMapTex) {
      const lm = texture(lightMapTex, uv(1)).rgb;
      return lm.mul(lm).mul(25);
    }
    if (surface.vertexLight) {
      const vl = attribute('_vlight', 'vec4').rgb;
      return vl.mul(vl).mul(25);
    }
    return vec3(0);
  })();

  if (surface.unlit) {
    mat.emissiveNode = frontRgb;
  } else {
    // Multiply albedo by baked indirect irradiance (Source 2 E/pi) for front faces only.
    mat.emissiveNode = select(frontFacing, frontRgb.mul(bakedNode).mul(0.65), vec3(0));
  }

  // Alpha + glass opacity
  const baseAlpha = composedColor.a.mul(source.opacity);
  if (glass) {
    mat.opacityNode = clamp(baseAlpha.add(glass[0] * 0.25), 0.08, 0.92);
  } else if (mat.transparent) {
    mat.opacityNode = baseAlpha;
  }

  // Unified TSL roof cut + alpha test (automatically shared by color and shadow passes!)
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

// Keep unused imports clean for future vector uniform extensions
export const _tslTypes = { Vector2, Vector3, Vector4 };
